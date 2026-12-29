import { msg } from "./i18n";
import shortcuts from "../../../crates/protocol/src/native/shortcuts.json";
import { builtins } from "./claudeBuiltins";
import { guide } from "./claudeGuide";
import { settings } from "./claudeSettings";
import { fetchPage, skills, styles, validMcp } from "./structured";
import { record, text } from "./api";
import { check, nativeModel } from "./sessions";
import type { Copy } from "./Access";

function count(value: unknown, maximum: number) {
  check(
    typeof value === "number" &&
      Number.isInteger(value) &&
      value >= 0 &&
      value <= maximum,
  );
  return value;
}
function names(value: unknown, max: number, valid: (s: string) => boolean) {
  check(
    Array.isArray(value) &&
      value.length <= max &&
      value.every((v) => typeof v === "string" && valid(v)) &&
      new Set(value).size === value.length,
  );
  return value as string[];
}

export function claudeSession(value: unknown) {
  const data = record(value);
  const ctx = data.context === undefined ? undefined : record(data.context);
  if (ctx)
    check(
      Object.keys(ctx).length === 3 && typeof ctx.autoCompact === "boolean",
    );
  check(
    (data.projectGuide === undefined ||
      typeof data.projectGuide === "boolean") &&
      (data.fetchPage === undefined || fetchPage(data.fetchPage)) &&
      (data.thinkingOff === undefined ||
        typeof data.thinkingOff === "boolean") &&
      (data.historyProbe === undefined ||
        (data.historyProbe === true && data.resumed === true)) &&
      !(ctx && data.listing !== undefined) &&
      Object.keys(data).length ===
        (ctx || data.listing !== undefined ? 10 : 9) +
          (data.fetchPage === undefined ? 0 : 1) +
          (data.historyProbe === undefined ? 0 : 1) +
          (data.thinkingOff === undefined ? 0 : 1) +
          (data.projectGuide === undefined ? 0 : 1) +
          (data.sessionActions === undefined ? 0 : 1) +
          (data.builtinSkills === undefined ? 0 : 1) &&
      typeof data.forkPending === "boolean" &&
      !(data.resumed && data.forkPending) &&
      typeof data.resumed === "boolean",
  );
  const style = text(data.style);
  const available = names(data.styles, 5, (s) => styles.includes(s));
  check(available.includes(style));
  const level = text(data.appliedEffort);
  check(["low", "medium", "high", "xhigh", "max"].includes(level));
  const limit = ctx ? count(ctx.limit, 4294967295) : 1000000;
  check(limit > 0);
  const result = data.listing === undefined ? undefined : listing(data.listing);
  if (
    result?.kind === "history" ||
    result?.kind === "historyUnavailable" ||
    result?.kind === "records" ||
    result?.kind === "recordsUnavailable"
  )
    check(data.historyProbe === true);
  if (result?.kind === "config")
    check(
      Array.isArray(data.settings) &&
        result.groups.length === data.settings.length + 1,
    );
  return {
    listing: result,
    style,
    styles: available,
    projectGuide: data.projectGuide === true,
    builtinSkills:
      data.builtinSkills === undefined
        ? []
        : names(data.builtinSkills, skills.length, (s) => skills.includes(s)),
    sessionActions:
      data.sessionActions === undefined
        ? []
        : names(data.sessionActions, data.resumed ? 7 : 0, (s) =>
            [
              "rename",
              "goal",
              "color",
              "code-review",
              "recap",
              "list-agents",
              "clear",
            ].includes(s),
          ),
    thinkingOff: data.thinkingOff === true,
    level,
    limit,
    ...(fetchPage(data.fetchPage) ? { fetchPage: data.fetchPage } : {}),
    historyProbe: data.historyProbe === true,
    resumed: data.resumed,
    pending: data.forkPending,
    auto: ctx ? ctx.autoCompact === true : true,
    used: ctx ? count(ctx.used, 4294967295) : undefined,
    agents: names(data.agents, 64, (s) =>
      /^[a-zA-Z0-9][a-zA-Z0-9._-]{0,63}$/.test(s),
    ),
    sources: names(data.settings, 5, (s) =>
      [
        "userSettings",
        "projectSettings",
        "localSettings",
        "policySettings",
        "flagSettings",
      ].includes(s),
    ),
    servers: count(data.mcpServers, 256),
    commands: count(data.commands, 2048),
  };
}

export function claudeRows(
  data: ReturnType<typeof claudeSession>,
  model: string,
  t: Copy,
  query = "",
) {
  const search = query.trim().toLowerCase();
  const notice =
    data.listing?.kind === "mcpDisabled" ||
    (data.listing?.kind === "mcp" && !data.listing.tools.length) ||
    ((data.listing?.kind === "cli" ||
      data.listing?.kind === "builtins" ||
      data.listing?.kind === "sdk") &&
      data.listing.state !== "verified")
      ? data.listing.kind
      : undefined;
  const rows = [
    ...listingRows(data.listing, t, data.sources),
    [
      "model",
      model + " · " + msg(t, "claudesession.sessionEffort") + " " + data.level,
    ],
    [
      "context",
      (data.pending
        ? msg(t, "claudesession.branchPreparedSendToSave")
        : data.resumed
          ? msg(t, "claudesession.resumed")
          : msg(t, "pane.newSession2")) +
        " · " +
        (data.used === undefined
          ? msg(t, "claudesession.useContextForTokenCounts")
          : data.used + " / " + data.limit + " tokens"),
    ],
    [
      "context",
      data.used === undefined
        ? msg(t, "claudesession.claudeCodeCountsTokensAtTheConfigured")
        : msg(t, "claudesession.autoCompact") +
          " · " +
          (data.auto
            ? msg(t, "claudesession.on")
            : msg(t, "claudesession.off")),
    ],
    [
      "agents",
      msg(t, "claudesession.reportedByClaudeCode") +
        " · " +
        (data.agents.join(", ") || "0"),
    ],
    [
      "mcp",
      msg(t, "claudesession.serversInThisConnection") + " · " + data.servers,
    ],
    [
      "config",
      msg(t, "claudesession.style") +
        " · " +
        data.style +
        " · " +
        data.styles.join(", "),
    ],
    ...(
      [
        ["policySettings", msg(t, "claudesession.managedPolicy")],
        ["flagSettings", msg(t, "claudesession.launch")],
        ["localSettings", msg(t, "claudesession.projectLocal")],
        ["projectSettings", msg(t, "pane.project")],
        ["userSettings", msg(t, "claudesession.user")],
      ] as const
    ).map(
      ([name, title]) =>
        [
          "config",
          title +
            " · " +
            name +
            " · " +
            (data.sources.includes(name)
              ? msg(t, "claudesession.reported")
              : msg(t, "claudesession.notReported")),
        ] as const,
    ),
    [
      "config",
      msg(t, "claudesession.languageAndStyleApplyOnceManagePersistent"),
    ],
    [
      "config",
      msg(t, "claudesession.nativeTextCommands") + " · " + data.commands,
    ],
    ["config", msg(t, "claudesession.restrictedModeUseHostToCheckSign")],
    [
      "plugins",
      msg(t, "claudesession.refreshPluginsAndCheckWorkspaceManifestsWhen"),
    ],
  ] as const;
  const shown = rows.filter(
    ([name, value]) =>
      name === notice ||
      name.includes(search) ||
      value.toLowerCase().includes(search),
  );
  if (
    data.listing?.kind === "config" &&
    data.listing.layers?.state === "unavailable"
  ) {
    shown.unshift([
      "config",
      msg(t, "claudesession.fileCheckUnavailableCheckTheFilesAnd"),
    ]);
  }
  return shown;
}

export const inspections = shortcuts.inspections;

export function lookupQuery(name: string) {
  return inspections.find((item) => item.name === name)?.query ?? "";
}

function versionLabel(value: unknown): value is string {
  return (
    typeof value === "string" &&
    value.length <= 64 &&
    /^v?[0-9][0-9A-Za-z.+_-]*$/.test(value)
  );
}

function listing(value: unknown) {
  const row = record(value);
  const kind = text(row.kind);
  const size = Object.keys(row).length;
  const list = (v: unknown) =>
    names(v, 256, (s) => /^[A-Za-z0-9][A-Za-z0-9._:-]{0,95}$/.test(s));
  const n = (v: unknown) => count(v, 4294967295);
  switch (kind) {
    case "config": {
      check(
        size === (row.layers === undefined ? 2 : 3) &&
          Array.isArray(row.groups) &&
          row.groups.length >= 1 &&
          row.groups.length <= 6,
      );
      const projectGroup = (v: unknown) => {
        const group = record(v);
        check(Object.keys(group).length === 2);
        const fields = names(group.fields, settings.size, (key) =>
          settings.has(key),
        );
        check(fields.every((key, i) => !i || key > (fields[i - 1] ?? "")));
        return { fields, hidden: n(group.hidden) };
      };
      const groups = row.groups.map(projectGroup);
      if (row.layers === undefined)
        return { kind, groups, layers: undefined } as const;
      const layer = record(row.layers);
      if (layer.state === "unavailable") {
        check(Object.keys(layer).length === 1);
        return { kind, groups, layers: { state: "unavailable" } } as const;
      }
      check(
        layer.state === "read" &&
          Object.keys(layer).length === ("notReturned" in layer ? 7 : 6) &&
          Array.isArray(layer.groups) &&
          layer.groups.length === 4 &&
          typeof layer.filtered === "boolean" &&
          typeof layer.denied === "boolean",
      );
      const sources = layer.groups.map((v: unknown) =>
        v === null ? null : projectGroup(v),
      );
      let notReturned: string[][] | undefined;
      if ("notReturned" in layer) {
        check(
          Array.isArray(layer.notReturned) && layer.notReturned.length === 4,
        );
        notReturned = layer.notReturned.map((value: unknown, i: number) => {
          const { fields } = projectGroup({ fields: value, hidden: 0 });
          const source = sources[i];
          check(
            fields.every((name) => source && !source.fields.includes(name)),
          );
          return fields;
        });
      }
      return {
        kind,
        groups,
        layers: {
          state: "read",
          groups: sources,
          notReturned,
          effective: projectGroup(layer.effective),
          filtered: layer.filtered,
          denied: layer.denied,
          warnings: count(layer.warnings, 1024),
        },
      } as const;
    }
    case "permissions":
      check(size === 5 && typeof row.managed === "boolean");
      return {
        kind,
        ask: n(row.ask),
        deny: n(row.deny),
        allow: n(row.allow),
        managed: row.managed,
      } as const;
    case "hooks":
      check(size === 4 && typeof row.disabled === "boolean");
      return {
        kind,
        events: list(row.events),
        disabled: row.disabled,
        configured: n(row.configured),
      } as const;
    case "plugins": {
      const manifests = "manifests" in row ? record(row.manifests) : undefined;
      check(size === (manifests ? 5 : 4) && typeof row.held === "boolean");
      const status = (
        s: unknown,
      ): "passed" | "refused" | "absent" | "unavailable" => {
        check(
          s === "absent" ||
            s === "unavailable" ||
            s === "passed" ||
            s === "refused",
        );
        return s;
      };
      if (manifests) check(Object.keys(manifests).length === 2);
      return {
        kind,
        names: list(row.names),
        held: row.held,
        manifests: manifests
          ? {
              plugin: status(manifests.plugin),
              marketplace: status(manifests.marketplace),
            }
          : undefined,
        errors: n(row.errors),
      } as const;
    }
    case "mcpDisabled":
      check(size === 1);
      return { kind } as const;
    case "mcp": {
      const tools = row.tools;
      check(
        size === 2 &&
          Array.isArray(tools) &&
          tools.length <= 32 &&
          tools.every(validMcp) &&
          new Set(tools.map((t) => t.name)).size === tools.length,
      );
      return { kind, tools } as const;
    }
    case "usage": {
      const usd = text(row.usd);
      check(
        size === 6 &&
          typeof row.limits === "boolean" &&
          /^(0|[1-9][0-9]{0,11})([.][0-9]{1,12})?$/.test(usd),
      );
      return {
        kind,
        usd,
        apiMs: n(row.apiMs),
        added: n(row.added),
        removed: n(row.removed),
        limits: row.limits,
      } as const;
    }
    case "records": {
      const messages = count(row.messages, 4096),
        agents = count(row.agents, 32),
        children = count(row.children, 4096),
        replies = count(row.replies, 4096);
      check(
        ((size === 5 && !("branchPreview" in row)) ||
          (size === 6 &&
            (row.branchPreview === "verified" ||
              row.branchPreview === "unavailable"))) &&
          messages > 0 &&
          agents <= children &&
          (agents === 0) === (children === 0) &&
          replies <= children,
      );
      return {
        kind,
        messages,
        agents,
        children,
        replies,
        branchPreview: row.branchPreview,
      } as const;
    }
    case "recordsUnavailable":
      check(size === 1);
      return { kind } as const;
    case "history": {
      const users = count(row.users, 4096);
      const assistants = count(row.assistants, 4096);
      check(
        ((size === 5 && !("tagged" in row)) ||
          (size === 6 && typeof row.tagged === "boolean")) &&
          users + assistants > 0 &&
          users + assistants <= 4096 &&
          typeof row.archived === "boolean",
      );
      return {
        kind,
        users,
        assistants,
        agents: count(row.agents, 256),
        archived: row.archived,
        ...(typeof row.tagged === "boolean" ? { tagged: row.tagged } : {}),
      } as const;
    }
    case "historyUnavailable":
      check(size === 1);
      return { kind } as const;
    case "cost": {
      const usd = text(row.usd);
      check(
        size === 3 &&
          typeof row.uncertain === "boolean" &&
          /^(0|[1-9][0-9]{0,11})([.][0-9]{1,12})?$/.test(usd),
      );
      return { kind, usd, uncertain: row.uncertain } as const;
    }
    case "cli":
    case "builtins":
    case "sdk":
      if (kind === "sdk" && row.state === "verified" && row.controls === true) {
        if (size === 4 && row.launch === true)
          return {
            kind,
            state: row.state,
            controls: true,
            launch: true,
          } as const;
        check(size === 3);
        return { kind, state: row.state, controls: true } as const;
      }
      check(
        size === 2 &&
          (row.state === "verified" ||
            row.state === "disabled" ||
            row.state === "unavailable"),
      );
      return { kind, state: row.state } as const;
    case "host":
      check(
        ((size === 4 && !("help" in row)) ||
          (size === 5 &&
            (row.help === "verified" || row.help === "unavailable"))) &&
          (row.login === "environmentKey" || row.login === "token") &&
          row.restricted === true &&
          (row.version === null || versionLabel(row.version)),
      );
      return {
        kind,
        version: row.version,
        help: row.help,
        login: row.login,
      } as const;
    case "version":
      check(size === 2 && versionLabel(row.version));
      return { kind, version: row.version } as const;
    case "commands":
      check(size === 3);
      return {
        kind,
        names: list(row.names),
        hidden: count(row.hidden, 2048),
      } as const;
    case "models":
      check(size === 2);
      return {
        kind,
        names: names(row.names, 256, (name) => {
          const separator = name.includes(" → ") ? " → " : ":";
          const split = name.indexOf(separator);
          return (
            split > 0 &&
            nativeModel(name.slice(0, split)) &&
            nativeModel(name.slice(split + separator.length))
          );
        }),
      } as const;
    case "styles":
    case "skills":
      check(size === 2);
      return { kind, names: list(row.names) } as const;
    default:
      throw new Error("Unexpected inspection");
  }
}

function listingRows(
  data: ReturnType<typeof listing> | undefined,
  t: Copy,
  sources: string[],
) {
  const rows: [string, string][] = [];
  if (!data) return rows;
  const add = (s: string) => rows.push([data.kind, s]);
  switch (data.kind) {
    case "config":
      add(msg(t, "claudesession.inspectionOnlyValuesHidden"));
      data.groups.forEach(({ fields, hidden }, i) => {
        const source = i ? sources[i - 1] : msg(t, "claudesession.effective");
        add(
          source +
            msg(t, "claudesession.fields") +
            fields.length +
            msg(t, "claudesession.omitted") +
            hidden,
        );
        for (const field of fields) add(source + " · " + field);
      });
      if (data.layers?.state === "read") {
        const layers = data.layers;
        add(msg(t, "claudesession.sdkFilePreviewSeparateFromActiveCLI"));
        add(
          layers.filtered
            ? msg(t, "claudesession.escalatingDefaultModeFiltered")
            : msg(t, "claudesession.noDefaultModeFiltered"),
        );
        add(
          layers.denied
            ? msg(t, "claudesession.modelNameMatchesADenialCheckHost")
            : msg(t, "claudesession.noModelNameMatchAccessUnconfirmed"),
        );
        add(msg(t, "claudesession.modelCheckWarnings") + layers.warnings);
        const labels = [
          msg(t, "claudesession.user"),
          msg(t, "pane.project"),
          msg(t, "claudesession.local"),
          msg(t, "claudesession.managed"),
          msg(t, "claudesession.merged"),
        ];
        [...layers.groups, layers.effective].forEach((group, i) => {
          const source = "SDK " + labels[i];
          if (group === null) {
            add(source + msg(t, "claudesession.fileAbsent"));
            return;
          }
          add(
            source +
              msg(t, "claudesession.fields") +
              group.fields.length +
              msg(t, "claudesession.omitted") +
              group.hidden,
          );
          for (const field of group.fields) add(source + " · " + field);
          for (const field of layers.notReturned?.[i] ?? [])
            add(
              source + msg(t, "claudesession.notReturnedUnderThisName") + field,
            );
        });
        if (layers.notReturned?.some((fields) => fields.length))
          add(msg(t, "claudesession.checkAliasesAndSourceRestrictionsOnThe"));
      }
      break;
    case "records":
      add(msg(t, "claudesession.importVerifiedInMemoryNoSavedCopy"));
      add(
        msg(t, "claudesession.conversationRecords") +
          data.messages +
          msg(t, "claudesession.subagents") +
          data.agents,
      );
      add(
        msg(t, "claudesession.subagentRecords") +
          data.children +
          msg(t, "claudesession.textReplies") +
          data.replies,
      );
      if (data.branchPreview === "verified")
        add(msg(t, "claudesession.fullAndFirstMessageCopiesVerifiedAnd"));
      if (data.branchPreview === "unavailable")
        add(msg(t, "claudesession.branchPreviewUnavailableCheckTheSDKAnd"));
      return rows;
    case "recordsUnavailable":
      return [
        ["records", msg(t, "claudesession.checkTheSDKHistorySizeAndFiles")],
      ];
    case "history":
      add(
        data.archived
          ? msg(t, "studio.archived")
          : msg(t, "claudesession.active"),
      );
      add(
        msg(t, "claudesession.userRecords") +
          data.users +
          msg(t, "claudesession.assistantRecords") +
          data.assistants,
      );
      add(msg(t, "claudesession.subagentHistories") + data.agents);
      add(msg(t, "claudesession.recordsVerifiesCopiesInMemoryWithoutSaving"));
      if (data.tagged !== undefined) {
        add(msg(t, "claudesession.nativeTitleTitleToRenameViaSDK"));
        add(
          data.archived
            ? msg(t, "claudesession.nativeUnarchiveToReopen")
            : msg(t, "claudesession.nativeArchiveMarksThisHistoryUntilThe"),
        );
        add(
          data.tagged
            ? msg(t, "claudesession.taggedNativeUntagToRemove")
            : msg(t, "claudesession.noTagNativeTagLabelToAdd"),
        );
      }
      return rows;
    case "historyUnavailable":
      return [
        ["history", msg(t, "claudesession.checkSDKAndTheBoundHistoryOn")],
      ];
    case "cost":
      add(
        msg(t, "claudesession.nativeEstimateUSD") +
          data.usd +
          msg(t, "claudesession.mayExcludeEarlierProcesses"),
      );
      if (data.uncertain)
        add(msg(t, "claudesession.unknownModelPricingEstimateMayBeInaccurate"));
      break;
    case "cli":
      if (data.state === "disabled")
        add(msg(t, "claudesession.disabledAskTheHostToEnableOffline"));
      else if (data.state === "unavailable")
        add(msg(t, "claudesession.unavailableCheckCLISDKAndLinuxIsolation"));
      else {
        add(msg(t, "claudesession.claudeCodeOfflineSamplesOnlyNoHost"));
        add(msg(t, "claudesession.authStatusTemporaryAccountSignedOutAgents"));
        add(msg(t, "claudesession.autoModeConfigMatchesDefaultsInThis"));
        add(msg(t, "claudesession.mcpAddLocalTestConnectedDuplicateRefused"));
        add(msg(t, "claudesession.mcpAddJsonProjectPendingApprovalUser"));
        add(msg(t, "claudesession.mcpGetAndListCheckedMcpRemove"));
        add(msg(t, "claudesession.localMarketplaceAddedListedAndRefreshed"));
        add(msg(t, "claudesession.pluginInstalledDetailsReadDisabledAndRe"));
        add(msg(t, "claudesession.version100101"));
        add(msg(t, "claudesession.pluginInitManifestValidatedPluginEvalFiles"));
      }
      return rows;
    case "builtins":
      for (const row of builtins(data.state, t)) add(row);
      return rows;
    case "sdk":
      if (data.state === "disabled")
        add(msg(t, "claudebuiltins.disabledAskTheHostOperatorToEnable"));
      else if (data.state === "unavailable")
        add(msg(t, "claudesession.checkSDKNodeAndLinuxIsolationOn"));
      else {
        add(msg(t, "claudesession.verifiedOfflineSDKAndClaudeCode"));
        add(msg(t, "claudesession.temporaryFilesOnlyNoHostChangesOr"));
        if ("controls" in data && data.controls) {
          add(
            msg(
              t,
              "claudesession.restrictedCLISetHasSubscribersAcknowledgedOn",
            ),
          );
          add(msg(t, "claudesession.cancelAsyncMessageNoMatchForAn"));
          add(
            msg(
              t,
              "claudesession.renameSessionTemporaryTitleChangedOtherSession",
            ),
          );
          add(msg(t, "claudesession.setColorControlUnsupportedHereUseColor"));
        }
        if ("launch" in data && data.launch) {
          add(msg(t, "claudesession.argvAndInitializeTemporaryPluginAndStyle"));
          add(msg(t, "claudesession.localAgentListedNoModelCall"));
          add(msg(t, "claudesession.externalMCPIgnoredInSafeModeOn"));
          add(
            msg(t, "claudesession.supporteddialogkindsRejectedWithoutAHandler"),
          );
          add(msg(t, "claudesession.abortcontrollerBothIdleProcessesExited"));
        }
        add(msg(t, "claudesession.startedAQueryAndClaimedAPrewarmed"));
        add(msg(t, "claudesession.readModelsCommandsAndAgentsWithoutAccount"));
        add(msg(t, "claudesession.reloadedStylesPluginsAndSkills"));
        add(msg(t, "claudesession.switchedToSonnetAndPlanModeChecked"));
        add(msg(t, "claudesession.readATemporaryFileAndSubmittedIts"));
        add(msg(t, "claudesession.mcpRegisteredOneSDKToolWithoutCalling"));
        add(msg(t, "claudesession.mcpDisabledRestoredAndRemovedTheTemporary"));
        add(msg(t, "claudesession.localSavedConciseAndVerifiedItAt"));
        add(msg(t, "claudesession.localRefusedALanguageWriteAndKept"));
        add(msg(t, "claudesession.userSavedMediumEffortForTheSelected"));
        add(
          msg(
            t,
            "claudesession.projectRecordedRefusalToLoadOutsideInstructions",
          ),
        );
        add(msg(t, "claudesession.noModelUsageNoMatchingTaskOr"));
        add(msg(t, "claudesession.fileRewindDisabledInThisTemporaryQuery"));
        add(msg(t, "claudesession.sdkServerResourceReadsAndReconnectRefused"));
        add(msg(t, "claudesession.inspectTheActualHostSettingsSeparatelyWith"));
      }
      return rows;
    case "host":
      add(data.version ? "Claude Code " + data.version : "Claude Code");
      add(
        data.login === "token"
          ? msg(t, "claudesession.tokenLogin")
          : msg(t, "claudesession.keyLogin"),
      );
      add(msg(t, "claudesession.onTheServerHostCheckClaudeAuth"));
      add(msg(t, "claudesession.keepCredentialsOnTheHostAfterA"));
      add(msg(t, "claudesession.installationAndProgramTrustNeedHostApproval"));
      add(msg(t, "claudesession.forSettingsCheckConfigPermissionsAndHooks"));
      add(msg(t, "claudesession.useClaudePluginListOnTheHost"));
      add(msg(t, "claudesession.useClaudeMcpHelpOnTheHost"));
      add(msg(t, "claudesession.hostBackgroundSessionsAndLogsStaySeparate"));
      add(msg(t, "claudesession.checkHostAgainForVersionAndSign"));
      if (data.help === "verified") {
        add(msg(t, "claudesession.verifiedHelpOnTheHostInspectA"));
        for (const row of guide) add(row);
      } else if (data.help === "unavailable")
        add(msg(t, "claudesession.helpCouldNotBeVerifiedCheckThe"));
      break;
    case "version":
      add(
        "Claude Code " +
          data.version +
          msg(t, "claudesession.nativeControlVerified"),
      );
      break;
    case "commands":
      add(
        msg(t, "claudesession.builtIns") +
          " · " +
          data.names.length +
          msg(t, "claudesession.hidden") +
          data.hidden,
      );
      add(msg(t, "claudesession.inspectionOnlyUseTheComposerMenuFor"));
      for (const name of data.names) {
        const notice = shortcuts.notices.find((entry) => entry.name === name);
        add(notice ? name + " · " + t(notice.en, notice.zh) : name);
      }
      break;
    case "mcpDisabled":
      add(msg(t, "claudesession.disabledByClaudeCodeAskTheHost"));
      break;
    case "mcp":
      add(
        data.tools.length
          ? msg(t, "claudesession.mcpToolNameTaskMcpCallName")
          : msg(t, "claudesession.noToolsAskTheServerOperatorTo"),
      );
      for (const tool of data.tools) {
        add(tool.name);
        if (tool.resource)
          add("/mcp-read " + tool.name + " · " + tool.resource);
      }
      break;
    case "usage":
      add(msg(t, "claudesession.nativeCheckMayExcludeEarlierProcesses"));
      add(
        msg(t, "claudesession.estimateUSD") +
          data.usd +
          " · API " +
          data.apiMs +
          " ms · " +
          msg(t, "claudesession.lines") +
          " +" +
          data.added +
          " −" +
          data.removed,
      );
      add(
        data.limits
          ? msg(t, "claudesession.checkLimitsOnHost")
          : msg(t, "claudesession.rateLimitsUnavailable"),
      );
      break;
    case "models":
    case "styles":
      add(
        data.kind === "models"
          ? msg(t, "claudesession.nativeAliasesModelShowsTheAuthorizedBinding")
          : msg(t, "claudesession.restrictedRefreshStyleSelectsForOneTurn"),
      );
      for (const name of data.names) add(name);
      break;
    case "permissions":
      add(
        msg(t, "claudesession.ask") +
          " " +
          data.ask +
          " · " +
          msg(t, "pane.deny") +
          " " +
          data.deny +
          " · " +
          msg(t, "claudesession.allow") +
          " " +
          data.allow,
      );
      if (data.managed) add(msg(t, "claudesession.managedRulesOnly"));
      add(msg(t, "claudesession.countsDescribeHostRulesEachToolStill"));
      break;
    case "hooks":
      add(msg(t, "claudesession.configuredHooks") + " · " + data.configured);
      if (data.disabled) add(msg(t, "claudesession.allHooksDisabled"));
      add(msg(t, "claudesession.knownEvents") + " · " + data.events.length);
      for (const event of data.events) add(event);
      break;
    case "plugins":
      add(
        data.held
          ? msg(t, "claudesession.refreshHeldToProtectThePromptCache")
          : msg(t, "claudesession.restrictedCheckOnlyNoSessionChange"),
      );
      add(
        msg(t, "claudesession.reportedPlugins") +
          " · " +
          data.names.length +
          " · " +
          msg(t, "claudesession.errors") +
          " " +
          data.errors,
      );
      if (data.manifests) {
        add(
          msg(t, "claudesession.isolatedCopiesReferencedFilesOmittedWhichCan"),
        );
        const labels = {
          absent: msg(t, "claudesession.fileAbsent2"),
          unavailable: msg(t, "claudesession.checkUnavailable"),
          passed: msg(t, "claudesession.passed"),
          refused: msg(t, "claudesession.copyHasErrorsOrWarnings"),
        };
        add("plugin.json · " + labels[data.manifests.plugin]);
        add("marketplace.json · " + labels[data.manifests.marketplace]);
        add(msg(t, "claudesession.onTheHostUseClaudePluginValidate"));
      }
      for (const name of data.names) add(name);
      break;
    case "skills":
      add(
        msg(t, "claudesession.skillsInThisRestrictedCheck") +
          " · " +
          data.names.length,
      );
      for (const name of data.names) add(name);
  }
  rows.unshift([
    data.kind,
    msg(t, "claudesession.checkSettingsAndPolicyInClaudeCode"),
  ]);
  return rows;
}
