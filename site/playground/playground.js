// The playground page: three editors in, Yonk's merge and semantic checks out.
import init, { merge as wasmMerge, version } from "./pkg/yonk_wasm.js";
import { EXAMPLES } from "./examples.js";
import { decodeState, encodeState } from "./share.js";

const $ = (id) => document.getElementById(id);
const fields = ["path", "style", "base", "ours", "theirs"];

/** Merge one file: {path, style, base, ours, theirs} -> result object. */
export function merge(input) {
  const out = JSON.parse(wasmMerge(JSON.stringify(input)));
  if (out.error) throw new Error(out.error);
  return out;
}

function state() {
  return Object.fromEntries(fields.map((f) => [f, $(f).value]));
}

function setState(s) {
  for (const f of fields) if (typeof s[f] === "string") $(f).value = s[f];
}

/** Git's own line merge of the same input: the engine merges a file of no known
    kind the way `git merge` does. */
function gitMerge(input) {
  return merge({ ...input, path: "file.unknown" });
}

/** The lines of `text` that `side` added to base, for colouring the results. */
function added(base, side) {
  const old = new Set(base.split("\n"));
  return new Set(side.split("\n").filter((l) => l.trim() && !old.has(l)));
}

function renderMerged(id, text, input) {
  const pre = $(id);
  pre.textContent = "";
  const a = added(input.base, input.ours);
  const b = added(input.base, input.theirs);
  for (const line of text.split(/(?<=\n)/)) {
    const bare = line.replace(/\n$/, "");
    const cls = /^(<{7}|={7}|>{7}|\|{7})/.test(bare) ? "marker"
      : a.has(bare) === b.has(bare) ? "" : a.has(bare) ? "add-ours" : "add-theirs";
    if (cls) {
      const span = document.createElement("span");
      span.className = cls;
      span.textContent = line;
      pre.append(span);
    } else {
      pre.append(line);
    }
  }
}

function plural(n, word) {
  return `${n} ${word}${n === 1 ? "" : "s"}`;
}

function badge(id, conflicts) {
  const el = $(id);
  el.className = "badge " + (conflicts ? "conflict" : "clean");
  el.textContent = conflicts ? plural(conflicts, "conflict") : "Merged";
  el.dataset.conflicts = String(conflicts);
}

const HOW = {
  entity: "merged by function",
  entry: "merged entry by entry",
  trivial: "taken as it is, only one side changed",
  "git-identical": "the same result as Git",
};

function render(r, git, input) {
  renderMerged("merged", r.merged, input);
  renderMerged("git-merged", git.merged, input);
  badge("status", r.conflicts);
  badge("git-status", git.conflicts);
  const how = HOW[r.strategy === "entity" && !r.language ? "entry" : r.strategy] || (r.language || !r.conflicts ? r.strategy : "merged by line, like Git");
  $("compare").textContent = `${r.language ? `Read as ${r.language}: ` : ""}${how}.`;
  const list = $("findings");
  list.textContent = "";
  const gitBreaks = r.git_breaks || [];
  if (!r.findings.length && !gitBreaks.length) {
    const li = document.createElement("li");
    li.className = "none";
    li.textContent = r.conflicts
      ? "The checks run once the conflict is solved."
      : "Nothing broken found in the merged result.";
    list.append(li);
  }
  const item = (f, prefix) => {
    const li = document.createElement("li");
    const kind = document.createElement("span");
    kind.className = "kind";
    kind.textContent = f.kind;
    li.append(kind, prefix + f.message);
    list.append(li);
  };
  for (const f of r.findings) item(f, "");
  // Why Yonk kept a conflict where git merges cleanly: git's result breaks.
  for (const f of gitBreaks) item(f, "in Git's clean result, so Yonk kept a conflict: ");
}

let pending = 0;
function scheduleMerge() {
  clearTimeout(pending);
  pending = setTimeout(run, 120);
}

function run() {
  clearTimeout(pending);
  try {
    const input = state();
    render(merge(input), gitMerge(input), input);
  } catch (e) {
    $("status").className = "badge conflict";
    $("status").textContent = "Error";
    $("merged").textContent = String(e);
  }
}

async function share() {
  const frag = await encodeState(state());
  history.replaceState(null, "", "#" + frag);
  try {
    await navigator.clipboard.writeText(location.href);
    $("share-status").textContent = "Link copied.";
  } catch {
    $("share-status").textContent = "Link is in the address bar.";
  }
}

function loadExample(id) {
  const ex = EXAMPLES.find((e) => e.id === id);
  if (!ex) return;
  setState({ ...ex, style: $("style").value });
  run();
}

async function main() {
  await init({ module_or_path: new URL("./pkg/yonk_wasm_bg.wasm", import.meta.url) });
  $("version").textContent = "yonk-wasm " + version();
  const select = $("example");
  for (const ex of EXAMPLES) select.append(new Option(ex.title, ex.id));
  select.addEventListener("change", () => loadExample(select.value));
  for (const f of fields) $(f).addEventListener("input", () => {
    if (f !== "style" && f !== "path") select.value = "";
    scheduleMerge();
  });
  $("style").addEventListener("change", run);
  $("share").addEventListener("click", share);
  $("clear").addEventListener("click", () => {
    select.value = "";
    setState({ base: "", ours: "", theirs: "" });
    run();
    $("ours").focus();
  });
  window.addEventListener("hashchange", async () => {
    const s = await decodeState(location.hash);
    if (s) { select.value = ""; setState(s); run(); }
  });

  const shared = await decodeState(location.hash);
  if (shared) {
    setState(shared);
    run();
  } else {
    select.value = EXAMPLES[0].id;
    loadExample(EXAMPLES[0].id);
  }
}

// For the headless-browser test (test/compare.mjs) and the curious.
window.yonkPlayground = { merge, gitMerge, encodeState, decodeState, ready: main() };
