// Discover host-managed prompts separately. Never start an extension, load a
// project package or inject the host's other skills into a model prompt here.
import { realpathSync } from "node:fs";
import { sep } from "node:path";

async function hostResources() {
  const loader = new DefaultResourceLoader({
    cwd: agentDir, agentDir,
    settingsManager: SettingsManager.inMemory({
      packages: settings.getPackages(),
      skills: settings.getSkillPaths(), prompts: settings.getPromptTemplatePaths(),
    }, { projectTrusted: false }),
    noExtensions: true, noThemes: true, noContextFiles: true, appendSystemPrompt: [], systemPrompt: "",
  });
  await loader.reload();
  const entries = [];
  for (const [kind, directory, items] of [
    ["template", "prompts", loader.getPrompts().prompts],
    ["skill", "skills", loader.getSkills().skills],
  ]) {
    const root = join(realpathSync(agentDir), directory) + sep;
    for (const item of items) {
      if (entries.length >= 128) break;
      if (!/^[A-Za-z0-9][A-Za-z0-9._-]{0,63}$/.test(item.name)) continue;
      try {
        const file = realpathSync(item.filePath);
        const info = item.sourceInfo;
        const packaged = info?.origin === "package";
        if (packaged && (info.scope !== "user" || !info.baseDir)) continue;
        const scope = packaged ? realpathSync(info.baseDir) + sep : root;
        if (!file.startsWith(scope) || !file.endsWith(".md")) continue;
        const stat = lstatSync(file);
        if (!stat.isFile() || stat.nlink !== 1 || stat.size > 32768) continue;
        const content = kind === "template" ? item.content : readFileSync(file, "utf8");
        if (!content.trim() || content.includes("\0")) continue;
        const revision = createHash("sha256").update(JSON.stringify([kind, item.name, content, ...(packaged ? [info.source, scope] : [])])).digest("hex");
        entries.push({ offer: { kind, name: item.name, revision }, item, content });
      } catch {
        // A missing resource is not a fallback to ordinary text.
      }
    }
  }
  return entries;
}

function selectedResource(available, requested) {
  return requested && available.find(({ offer }) => offer.kind === requested.kind &&
    offer.name === requested.name && offer.revision === requested.revision);
}

// Use the same immutable input and SDK helpers in both preflight and dispatch.
// An explicit resource never enters the extension command or template dispatcher.
async function expandResource(selected, text) {
  const { offer: { kind, name }, item, content } = selected;
  const prefix = "/" + kind + " " + name;
  if (typeof text !== "string" || (text !== prefix && !text.startsWith(prefix + " "))) return;
  const tail = text.slice(prefix.length);
  let expanded;
  if (kind === "template") {
    const { expandPromptTemplate } = await import(pathToFileURL(join(sdk, "dist/core/prompt-templates.js")));
    const input = "/" + name + tail;
    expanded = expandPromptTemplate(input, [item]);
    if (expanded === input) return;
  } else {
    // Use Pi's skill framing with the selected bytes. Never send the absolute
    // source directory, and never reread a replaced file after authorization.
    const { stripFrontmatter } = await import(pathToFileURL(join(sdk, "dist/utils/frontmatter.js")));
    const body = stripFrontmatter(content).trim();
    if (!body) return;
    const args = tail.trim();
    expanded = '<skill name="' + name + '">\n' + body + '\n</skill>' + (args ? '\n\n' + args : '');
  }
  if (expanded.trim() && Buffer.byteLength(expanded) <= 65536) return expanded;
}
