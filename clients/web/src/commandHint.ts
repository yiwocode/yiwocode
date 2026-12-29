import { msg } from "./i18n";
import type { claudeSession } from "./claudeSession";
import type { Copy } from "./Access";
import { agents, type turn } from "./structured";

function enrollPage(t: Copy) {
  return msg(t, "commandhint.noPublicPageEnrolledAskTheHost");
}
export function fetchUnavailable(
  draft: string,
  ready: boolean,
  page: string | undefined,
  t: Copy,
) {
  if (ready && !page && draft.trimStart().split(/\s/u, 1)[0] === "/fetch")
    return enrollPage(t);
}

export function reviewUnavailable(
  resumed: boolean | undefined,
  idle: boolean,
  t: Copy,
) {
  return idle && resumed === false
    ? msg(t, "commandhint.newSessionSendAClaudeMessageFirst")
    : msg(t, "commandhint.reviewUnavailableWhenIdleRecheckStatusFor");
}

export function commandHint(
  mode: string,
  info: ReturnType<typeof claudeSession>,
  output: ReturnType<typeof turn>,
  shell: boolean,
  t: Copy,
  draft = "",
) {
  const mcp = info.listing?.kind === "mcp" ? info.listing.tools : [];
  if (["init", "skill", "code-review"].includes(mode) && draft.includes("@"))
    return msg(t, "commandhint.removeToPreventAutomaticFileInclusionPaste");
  switch (mode) {
    case "read-state":
      return msg(t, "commandhint.readStateLatestTaskReuseThePrevious");
    case "root":
      return msg(t, "commandhint.rootSubdirTaskRegisterAProjectDirectory");
    case "init":
      return msg(t, "commandhint.initProjectTaskReviewEachReadAnd");
    case "skill": {
      const name = draft.trimStart().split(/\s+/u, 2)[1];
      if (
        name &&
        ["doctor", "update-config", "run", "loop"].includes(name) &&
        !info.builtinSkills.includes(name)
      )
        return msg(t, "commandhint.unavailableInThisSessionRecheckStatusOr");
      switch (name) {
        case "debug":
          return msg(t, "commandhint.keepDebugLogsOnTheHostThis");
        case "code-review":
          return msg(t, "commandhint.thisSkillStartsASeparateReviewAgent");
        case "update-config":
          return msg(t, "commandhint.settingsAdviceOnlyIncludesALargeSettings");
        case "doctor":
          return msg(t, "commandhint.troubleshootingAdviceOnlyNoToolsOrHost");
        case "loop":
          return msg(t, "commandhint.textOnlyNoRepeatOrTimerUse");
        case "run":
          return msg(t, "commandhint.textOnlyNoShellCommandOrTool");
      }
      return (
        msg(t, "commandhint.skillNameTaskNoTools") +
        info.builtinSkills.join(", ")
      );
    }
    case "suggest":
      return msg(t, "commandhint.suggestOffTaskOnAfterFirstReply");
    case "deny-tools":
      return msg(t, "commandhint.denyToolsEditWriteTaskBlockThese");
    case "checkpoint":
      return msg(t, "commandhint.checkpointOnTaskSaveNativeFileBackups");
    case "rewind":
      return msg(t, "commandhint.rewindLatestReviewTheAffectedFilesBefore");
    case "budget":
      return msg(t, "commandhint.budget11000000TaskUSDMillionthsEstimate");
    case "bare":
      return msg(t, "commandhint.bareOnTaskMinimalStartupNoTools");
    case "dynamic":
      return msg(t, "commandhint.dynamicOffTaskExcludeDynamicPromptSections");
    case "system":
      return msg(
        t,
        "commandhint.systemOutlineTaskReplaceInstructionsWithOutline",
      );
    case "append":
      return msg(t, "commandhint.appendOutlineTaskAddOutlineInstructionsNo");
    case "prompts":
      return msg(t, "commandhint.promptsHostTaskKeepToolApprovalsWith");
    case "delegate":
      return msg(
        t,
        "commandhint.delegateGeneralPurposeTaskReviewOneBackground",
      );
    case "language":
      return msg(t, "commandhint.languageChineseOrEnglishTaskThisTurn");
    case "receipt":
      return msg(t, "commandhint.receiptOnTaskCheckTheExactNative");
    case "use-model":
      return msg(t, "commandhint.useModelCurrentTaskApplyTheAuthorized");
    case "mode":
      return msg(t, "commandhint.modePlanTaskPlanWithReadRequests");
    case "native-archive":
      return msg(t, "commandhint.archiveThisNativeHistoryANewMessage");
    case "native-unarchive":
      return msg(t, "commandhint.unarchiveThisNativeHistory");
    case "native-title":
      return msg(t, "commandhint.nativeTitleTitleReplaceTheNativeHistory");
    case "native-tag":
      return msg(t, "commandhint.nativeTagLabelUpTo80Letters");
    case "native-untag":
      return msg(t, "commandhint.removeTheCurrentNativeHistoryTag");
    case "code-review":
      return msg(t, "commandhint.codeReviewTextSnippetSendsThatLine");
    case "rename":
      return msg(t, "commandhint.renameTitleUpTo80LettersDigits");
    case "color":
      return "/color red | blue | green | yellow | purple | orange | pink | cyan";
    case "recap":
      return msg(t, "commandhint.oneLineRecapCallsTheModel");
    case "list-agents":
      return msg(t, "commandhint.checkPeersOtherSessionsStayPrivate");
    case "goal":
      return msg(t, "commandhint.goalStatusClearRunConditionRunUses");
    case "thinking":
      return msg(t, "commandhint.thinkingOffTaskAskClaudeCodeTo");
    case "fetch":
      return info.fetchPage
        ? "/fetch " +
            info.fetchPage +
            msg(t, "commandhint.taskReviewURLAndPromptBeforeThe")
        : enrollPage(t);
    case "monitor":
      return msg(t, "commandhint.monitorShellTaskApproveOneHostCommand");
    case "job":
      return msg(t, "commandhint.jobShellTaskOneBackgroundCommandWith");
    case "watch":
      return msg(t, "commandhint.watchHooksTaskShowNativeHookEvent");
    case "mcp-read":
      return (
        msg(t, "commandhint.mcpReadNameDisplayRegisteredUIResource") +
        " · " +
        mcp
          .filter((t) => t.resource)
          .map((t) => t.name)
          .join(", ")
      );
    case "mcp-reconnect":
      return (
        msg(t, "commandhint.mcpReconnectNameReconnectServiceInThis") +
        " · " +
        mcp.map((t) => t.name).join(", ")
      );
    case "mcp-call":
      return (
        msg(t, "commandhint.mcpCallNameReviewJSONAndCall") +
        " · " +
        mcp.map((t) => t.name).join(", ")
      );
    case "mcp-tool":
      return (
        msg(t, "commandhint.chooseOneToolThenEnterATask") +
        " · " +
        mcp.map((t) => t.name).join(", ")
      );
    case "cron":
      return msg(t, "commandhint.within8MinUTCMinuteHourRecurring");
    case "wake":
      return msg(t, "commandhint.oneReminderAskFor60480Seconds");
    case "report":
      return msg(t, "commandhint.reviewTaskOnlyReadAndReportFindingsApprove");
    case "tools":
      return (
        msg(t, "commandhint.thisTurnNoneOrCommaSeparatedNames") +
        " · WebSearch / ScheduleWakeup (60–480s) / Read,NotebookEdit / EnterPlanMode,ExitPlanMode / Glob,Grep,ListAgents,ReportFindings,TaskCreate,TaskGet,TaskList,TaskUpdate,ToolSearch (+ Task*),Read,Edit,Write,AskUserQuestion" +
        (shell ? ",Bash / Workflow" : "")
      );
    case "agent":
      return (
        msg(t, "commandhint.mainRoleForThisTurnChooseA") +
        " · " +
        info.agents.filter((v) => agents.includes(v)).join(", ") +
        msg(t, "commandhint.exploreAndPlanAreReadOnly")
      );
    case "style":
      return (
        msg(t, "commandhint.styleForThisTurnChooseAName") +
        " · " +
        info.styles.join(", ")
      );
    case "autocompact":
      return (
        msg(t, "commandhint.autoCompactWindowForThisTurnTokens") +
        " · 100000–" +
        Math.min(1000000, info.limit)
      );
    case "json":
      return jsonHint(output, t);
    default:
      return "/" + mode;
  }
}

export function jsonHint(output: ReturnType<typeof turn>, t: Copy) {
  return output && "choice" in output && "outputFields" in output.choice
    ? msg(t, "commandhint.requiredJSONFieldsForThisTurn") +
        " · " +
        Object.keys(output.choice.outputFields).join(", ")
    : msg(t, "commandhint.useJsonCountIntegerOkBooleanFollowed");
}
