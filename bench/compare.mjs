// Optional same-machine guard against losing the algorithmic gains over 6b7e883.
// Pass baseline and candidate files in pairs. See docs/PERFORMANCE.md.
import assert from "node:assert/strict";
import { readFileSync, realpathSync } from "node:fs";

const floors = {
  frontend: {
    "read-last-five": 5,
    "map-500-findings": 20,
    "map-500-single-line": 20,
    "index-repeat-10k": 10,
    "include-edit-20k": 10,
    "pdf-long-paragraph": 4,
    "edit-1000": 20,
  },
  native: {
    "search-dense-2000": 10,
    "collab-apply-5000": 1.5,
    "history-identical-25k": 2,
    "sync-forward-inverse-1000": 2,
    "compat-repeated-figure": 5,
  },
  desktop: {
    "editor-script-32-keys": 1.5,
    "dense-search-ipc": 3,
  },
};

function checkSeries(samples, length) {
  assert(Array.isArray(samples) && samples.length === length);
  assert(samples.every(x => Number.isFinite(x) && x >= 0));
}

function desktop(file) {
  const data = JSON.parse(readFileSync(file, "utf8"));
  assert(["suite", "stress"].includes(data.mode));
  assert(data.version && data.tex);
  assert.equal(data.largePages, 12);
  checkSeries(data.largeKeyToFrameMs, 32);
  checkSeries(data.largeKeyDispatchMs, 32);
  if (data.mode === "suite") {
    assert.equal(data.smallPages, 1);
    checkSeries(data.smallKeyToFrameMs, 24);
    checkSeries(data.smallKeyDispatchMs, 24);
  }
  checkSeries([data.largeOpenMs, data.largeIndexMs, data.largePdfVisibleMs], 3);
  for (const [name, count] of Object.entries({
    openChapterMs: 1, agentReadMs: 11, stateMs: 11, searchIpcMs: 5, searchAgentMs: 3,
    agentFilesMs: 7, agentLintMs: 3, agentCountMs: 7, fileTreeIpcMs: 7, smallReadIpcMs: 7,
    largeReadIpcMs: 7, concurrentRead32Ms: 7, ipcEmptyMs: 7, pdfTextMs: 3, pdfRenderMs: 3, compileMs: 3,
  })) checkSeries(data[name], count);
  const metrics = {
    "editor-script-32-keys": 1000 * data.largeMetrics.ScriptDuration,
    "dense-search-ipc": median(data.searchIpcMs),
  };
  assert(Object.values(metrics).every(t => Number.isFinite(t) && t > 0));
  return { mode: data.mode, tex: data.tex, separate: data.separateProjectFolder, reads: data.largeIndexIPC, metrics };
}

function read(file) {
  const results = new Map();
  for (const line of readFileSync(file, "utf8").trim().split(/\r?\n/)) {
    const item = JSON.parse(line);
    assert(item.name && !results.has(item.name), "Missing or duplicate name in " + file);
    assert(Number.isFinite(item.medianMs) && item.medianMs >= 0, "Invalid median in " + file);
    if (item.samplesMs) {
      assert(item.samplesMs.every(t => Number.isFinite(t) && t >= 0));
      assert.equal(median(item.samplesMs), item.medianMs, item.name);
    }
    results.set(item.name, item);
  }
  return results;
}

function median(samples) {
  const sorted = [...samples].sort((a, b) => a - b);
  return (sorted[(sorted.length - 1) >> 1] + sorted[sorted.length >> 1]) / 2;
}

function checkDistinct(files) {
  assert.equal(new Set(files.map(file => realpathSync(file))).size, files.length, "Use a separate recording for every run");
}

function checkPairs(files) {
  assert(files.length >= 6 && files.length % 4 === 2, "Provide at least three pairs, with an odd pair count");
  checkDistinct(files);
}

// These recordings include variable system and display delays. Validate the
// work for every mode. Apply a timing floor only to uninstrumented editor JS.
const inputSchedule = /^(paced|relative)-(search|pages|small)$/;

function checkSessions(mode, files) {
  checkPairs(files);
  const schedule = inputSchedule.exec(mode);
  const times = [[], []];
  let tex;
  for (const [i, file] of files.entries()) {
    const r = JSON.parse(readFileSync(file, "utf8"));
    tex ??= r.tex;
    assert(tex && r.version);
    for (const run of mode === "startup" ? [r, ...r.reopens] : [r]) {
      assert.equal(run.mode, mode);
      assert.equal(run.tex, tex);
      assert.equal(run.version, r.version);
      checkSeries([run.registrationMs, run.dashboardMs, run.texReadyMs], 3);
      assert(run.registrationMs <= run.dashboardMs && run.dashboardMs <= run.texReadyMs);
    }
    if (mode === "startup") {
      assert.equal(r.reopens.length, 2);
      continue;
    }
    if (mode === "tools") {
      checkSeries(r.unversionedMs, 7);
      checkSeries(r.gitStatusMs, 11);
      checkSeries(r.envCachedMs, 7);
      checkSeries(r.envRefreshMs, 5);
      continue;
    }
    if (schedule) {
      const label = schedule[2] === "small" ? "small" : "large";
      assert.equal(r[label + "Pages"], { search: 12, pages: 100, small: 1 }[schedule[2]]);
      if (schedule[2] === "search") {
        assert.equal(r.treeLocaleNavUndo, true);
        assert.equal(r.searchLanguageAndTyping, true);
      }
      assert.equal(r.verifiedSave, true);
      const script = r[label + "Metrics"].ScriptDuration;
      assert(Number.isFinite(script) && script > 0);
      checkSeries(r.downMs, 120);
      assert.equal(r.downMs[0], 0);
      assert(r.downMs.every((x, j) => !j || x > r.downMs[j - 1]));
      for (const key of ["KeyDispatchMs", "KeyToFrameMs", "KeyToDomMs", "KeyToUpdatedFrameMs"]) {
        checkSeries(r[label + key], 120);
      }
      assert(r[label + "KeyToDomMs"].every((t, j) => t <= r[label + "KeyToUpdatedFrameMs"][j]));
      continue;
    }
    assert.equal(r.largePages, mode === "large-main" ? 100 : 12);
    const keys = mode === "cadence" || mode === "input" ? 120 : mode === "endurance" ? 75 : 32;
    checkSeries(r.largeKeyDispatchMs, keys);
    checkSeries(r.largeKeyToFrameMs, keys);
    if (mode === "input") {
      assert(Number.isFinite(r.largeMetrics.ScriptDuration) && r.largeMetrics.ScriptDuration > 0);
      checkSeries(r.largeKeyToDomMs, keys);
      checkSeries(r.largeKeyToUpdatedFrameMs, keys);
      assert(r.largeKeyToDomMs.every((t, i) => t <= r.largeKeyToUpdatedFrameMs[i]));
      continue;
    }
    if (mode === "flows") {
      assert.equal(r.treeLocaleNavUndo, true);
      assert.equal(r.searchLanguageAndTyping, true);
    }
    if (mode === "memory") {
      assert(r.samples.length > 2);
      let previous = -1;
      for (const s of r.samples) {
        assert.equal(s.count, r.samples[0].count);
        checkSeries([s.atMs, s.cpuSeconds, s.privateMiB, s.workingSetMiB], 4);
        assert(s.atMs > previous && s.count > 1 && s.privateMiB > 0 && s.workingSetMiB > 0);
        previous = s.atMs;
      }
      continue;
    }
    let scriptMs = r.largeMetrics.ScriptDuration * 1000;
    if (mode === "endurance") {
      assert.equal(r.cycles.length, 9);
      scriptMs = 0;
      for (const [j, sample] of r.cycles.entries()) {
        assert.equal(sample.keys, j * keys);
        checkSeries(sample.keyToFrameMs, j ? keys : 0);
        checkSeries([sample.heapMiB, sample.retainedMiB, sample.nodes, sample.listeners, sample.scriptMs], 5);
        assert(sample.heapMiB > 0 && sample.retainedMiB > 0 && sample.nodes > 0 && sample.listeners > 0);
        if (j) assert(sample.scriptMs > 0);
        scriptMs += sample.scriptMs;
      }
    }
    assert(Number.isFinite(scriptMs) && scriptMs > 0);
    times[i % 2].push(scriptMs);
  }
  if (times[0].length) {
    const [before, after] = times.map(median);
    console.log(mode, "script time (ms)", before, after);
    assert(before / after >= 1.5, "Expected at least 1.5x lower script time for " + mode);
  }
  console.log("Verified", files.length / 2, "pairs for", mode);
}

function checkTrees(files) {
  checkPairs(files);
  const times = [[], []];
  let reference;
  for (const [i, file] of files.entries()) {
    const r = JSON.parse(readFileSync(file, "utf8"));
    assert.equal(r.mode, "tree");
    assert.equal(r.treeActions, true);
    checkSeries(r.switchMs, 16);
    assert(r.switchScriptMs > 0 && Number.isFinite(r.switchScriptMs));
    assert.match(r.treeDom, /^[0-9a-f]{64}$/);
    assert.match(r.treeImage, /^[0-9a-f]{64}$/);
    if (i % 2 === 0) reference = r;
    else {
      assert.equal(r.treeDom, reference.treeDom, "Tree markup changed");
      assert.equal(r.treeImage, reference.treeImage, "Tree screenshot changed");
    }
    times[i % 2].push(r.switchScriptMs);
  }
  const [before, after] = times.map(median);
  console.log("Script time for 16 switches (ms)", before, after);
  assert(before / after >= 1.5, "Expected at least 1.5x lower script time for tree navigation");
}

function checkPreview(files) {
  checkPairs(files);
  const times = [[], []];
  let baseline;
  for (const [i, file] of files.entries()) {
    const r = JSON.parse(readFileSync(file, "utf8"));
    assert.equal(r.mode, "preview");
    assert.equal(r.largePages, 100);
    assert.equal(r.wordHits, 1000);
    assert(r.letterHits > 5000);
    assert(r.cachedCanvases > 0 && r.cachedCanvases <= 20);
    for (const [key, count] of Object.entries({
      pageJumpMs: 11, zoomMs: 6, forwardMs: 40, inverseMs: 40, wordNextMs: 24, letterNextMs: 24,
    })) checkSeries(r[key], count);
    for (const key of ["wordScriptMs", "letterScriptMs", "wordSearchMs", "letterSearchMs", "firstForwardMs"]) {
      assert(Number.isFinite(r[key]) && r[key] > 0, key);
    }
    if (i % 2 === 0) baseline = r;
    assert.equal(r.letterHits, baseline.letterHits);
    for (const key of ["previewSha256", "coordinatesSha256", "wordHighlightsSha256", "letterHighlightsSha256", "redrawSha256"]) {
      assert.match(r[key], /^[0-9a-f]{64}$/);
      assert.equal(r[key], baseline[key], key + " changed");
    }
    times[i % 2].push(r.letterScriptMs);
  }
  const [before, after] = times.map(median);
  console.log("Script time for 24 moves through dense PDF search results (ms)", before, after);
  assert(before / after >= 1.5, "Expected at least 1.5x lower script time for dense PDF search navigation");
  console.log("Verified page images, text, search highlights and source coordinates for", files.length / 2, "pairs.");
}

function checkEdits(files) {
  checkPairs(files);
  let baseline;
  const times = [[], []];
  for (const [i, file] of files.entries()) {
    const r = JSON.parse(readFileSync(file, "utf8"));
    assert.equal(r.mode, "edits");
    assert.equal(r.bulkPages, 1);
    assert.equal(r.findings, 500);
    assert.match(r.editsSha256, /^[0-9a-f]{64}$/);
    if (i % 2 === 0) baseline = r;
    assert.equal(r.editsSha256, baseline.editsSha256, "Findings, edits, checkpoints or search hits differ");
    for (const samples of [r.editMs, r.checkMs, r.compatMs]) checkSeries(samples, 5);
    times[i % 2].push(median(r.editMs));
  }
  const [before, after] = times.map(median);
  console.log("Agent edit of 1,000 locations including save (ms)", before, after);
  assert(before > 0 && after > 0 && before / after >= 1.5, "Expected at least 1.5x faster batch edits");
}

function checkBuilds(file) {
  const jobs = new Map();
  for (const line of readFileSync(file, "utf8").trim().split(/\r?\n/)) {
    const { doc, phase, sample, status, errors, warnings, pageCountHint, pages, preambleCache,
      textLayoutSha256, pixelsSha256, passes, durationMs, elapsedMs, toolMs } = JSON.parse(line);
    const key = `${doc}/${phase}/${sample}`;
    assert(["article", "beamer", "progress-report", "thesis60", "tikzheavy"].includes(doc));
    assert(["cold", "cached", "normal"].includes(phase));
    assert([0, 1, 2].includes(sample) && !jobs.has(key), "Duplicate or invalid sample " + key);
    assert.equal(status, "success", key);
    assert.equal(errors, 0, key);
    assert(Number.isInteger(warnings) && warnings >= 0, key);
    // These fixtures and the reference TeX Live installation support the cache.
    assert.equal(preambleCache, { cold: "pending", cached: "used", normal: "off" }[phase], key);
    assert(Number.isInteger(pages) && pages > 0, key);
    // The generated fixtures must finish every tool successfully and report
    // the page count seen by the independent reader, even if both versions
    // were to make the same mistake.
    assert.equal(pageCountHint, pages, "Incorrect page count for " + key);
    assert.match(textLayoutSha256, /^[0-9a-f]{64}$/);
    assert.match(pixelsSha256, /^[0-9a-f]{64}$/);
    assert(passes.length > 0 && [durationMs, elapsedMs, toolMs].every(x => Number.isFinite(x) && x > 0), key);
    assert(passes.every(p => p.tool && p.label && Number.isFinite(p.ms) && p.ms >= 0 && p.exitCode === 0),
      "Build results differ from the expected successful passes for " + key);
    assert.equal(toolMs, passes.reduce((sum, pass) => sum + pass.ms, 0), key);
    jobs.set(key, { warnings, pageCountHint, pages, preambleCache, textLayoutSha256, pixelsSha256,
      passes: passes.map(({ tool, label, exitCode }) => [tool, label, exitCode]) });
  }
  assert.equal(jobs.size, 45, "Incomplete build matrix");
  return jobs;
}

// The opt-in seven-member test prints a line only after each snapshot has
// matched. Check the default workload, restart and final test outcome before
// timing transfer waits. Ignore Cargo's build time and progress messages.
function checkCollaboration(files) {
  checkPairs(files);
  const runs = files.map(file => {
    const lines = readFileSync(file, "utf8").split(/\r?\n/).filter(l => /^(LOAD |test result:)/.test(l));
    const take = pattern => {
      const line = lines.shift();
      const match = line?.match(pattern);
      assert(match, "Missing or unexpected collaboration step in " + file + " (" + line + ")");
      return match;
    };
    assert.equal(lines.shift(), "LOAD project: 602 text files (2.4 MB), 65 binary files (87.8 MB); " +
      "4 editors + 2 read-only members besides the host");
    take(/^LOAD share: \d+\.\d{2} s$/);
    const waits = [];
    let joins = 0;
    for (const name of ["Editor0", "Editor1", "Editor2", "Editor3", "Viewer4", "Viewer5"]) {
      const [, member, initial, more] = take(/^LOAD join (\w+): first sync (\d+\.\d{2}) s, every file (\d+\.\d{2}) s more$/);
      assert.equal(member, name);
      waits.push(Number(more));
      joins += Number(initial) + Number(more);
    }
    take(/^LOAD concurrent work by 5 members: \d+\.\d{2} s; every copy identical \d+\.\d{2} s later$/);
    assert.equal(lines.shift(), "LOAD final project: 682 shared files");
    take(/^LOAD slowest stop: (?:Ann|Editor[0-3]|Viewer[45]) \d+\.\d{2} s$/);
    take(/^LOAD restart of all 7: stop \d+\.\d{2} s, resume \d+\.\d{2} s, all connected \d+\.\d{2} s, next edit everywhere \d+\.\d{2} s$/);
    const total = Number(take(/^test result: ok\. 1 passed; 0 failed; 0 ignored; 0 measured; \d+ filtered out; finished in (\d+\.\d{2})s$/)[1]);
    assert.equal(lines.length, 0);
    // Six sequential joins, with each of twelve durations rounded to 0.01 s.
    assert(Number.isFinite(total) && total > 0 && joins <= total + 0.07);
    return { total, wait: median(waits) };
  });
  for (const [key, minimum] of [["wait", 3], ["total", 1.5]]) {
    const side = k => median(runs.filter((_, i) => i % 2 === k).map(r => r[key]));
    const before = side(0), after = side(1);
    console.log(`Collaboration ${key} (s): ${before.toFixed(3)} → ${after.toFixed(3)} (minimum ${minimum}x)`);
    assert(after > 0 && before / after >= minimum, "Below " + minimum + "x for collaboration " + key);
  }
}

const [suite, ...files] = process.argv.slice(2);
// The original application adds a spurious page to the 40-plot fixture
// when using a dumped format. Check the corrected output against both
// applications' full TeX runs for exactly the same edit. Keep the older
// strict release-to-release check available for historical runs.
function checkLayoutCorrection(files) {
  assert.equal(files.length, 2, "Provide the reference and candidate compile JSONL files");
  checkDistinct(files);
  const [before, after] = files.map(checkBuilds);
  const visual = ({ warnings, pageCountHint, pages, textLayoutSha256, pixelsSha256 }) =>
    ({ warnings, pageCountHint, pages, textLayoutSha256, pixelsSha256 });
  for (const [key, old] of before) {
    const current = after.get(key);
    if (key.startsWith("tikzheavy/cached/")) {
      assert.equal(old.pages, 23);
      assert.equal(current.pages, 22);
      assert.equal(current.warnings, old.warnings, "Unexpected warning change for " + key);
      assert.deepEqual(current.passes, old.passes);
      assert.notEqual(old.textLayoutSha256, current.textLayoutSha256);
      assert.notEqual(old.pixelsSha256, current.pixelsSha256);
    } else if (key === "tikzheavy/normal/0") {
      // Switching away from the broken format changes the page count and
      // previously triggered one extra pass. Both builds must converge.
      const pass = ["pdflatex", "pdflatex", 0];
      assert.deepEqual(old.passes, [pass, pass]);
      assert.deepEqual(current, { ...old, passes: [pass] });
    } else {
      assert.deepEqual(current, old, "Unexpected build difference for " + key);
    }
    if (key.includes("/cached/")) {
      const sameEdit = key.replace("/cached/", "/normal/");
      for (const jobs of [before, after]) {
        assert.deepEqual(visual(current), visual(jobs.get(sameEdit)), "Cached layout differs for " + key);
      }
    }
  }
  const total = jobs => [...jobs.values()].reduce((n, job) => n + job.pages, 0);
  assert.equal(total(before), 1095);
  assert.equal(total(after), 1092);
  console.log("Verified 45 builds per release. All 15 cached edits match both full compilations.");
}

if (suite === "collab") {
  checkCollaboration(files);
} else if (suite === "compile-layout") {
  checkLayoutCorrection(files);
} else if (suite === "compile") {
  assert.equal(files.length, 2, "Provide the two compile JSONL files");
  checkDistinct(files);
  const [before, after] = files.map(checkBuilds);
  let pages = 0;
  for (const [key, job] of before) {
    assert.deepEqual(after.get(key), job, "Build results differ for " + key);
    pages += job.pages;
  }
  console.log(`Verified ${before.size} builds and ${pages} pages per version.`);
} else if (suite === "edits") {
  checkEdits(files);
} else if (suite === "preview") {
  checkPreview(files);
} else if (suite === "tree") {
  checkTrees(files);
} else if (inputSchedule.test(suite) || ["startup", "tools", "flows", "memory", "endurance", "cadence", "input", "large-main"].includes(suite)) {
  checkSessions(suite, files);
} else {
  compareTimes(suite, files);
}

function compareTimes(suite, files) {
  assert(Object.hasOwn(floors, suite), "Provide frontend, native, compile, collab, desktop or a documented desktop mode");
  checkPairs(files);
  const ui = suite === "desktop" ? files.map(desktop) : null;
  const runs = ui ? ui.map(({ mode, tex, separate, reads, metrics }, i) => {
    assert.equal(mode, ui[0].mode);
    assert.equal(tex, ui[0].tex);
    assert.equal(separate, ui[0].separate, "Project placement differs between recordings");
    const count = mode === "stress" ? 2000 : 500;
    assert(Number.isInteger(reads) && reads > 0);
    // The generated project has one large source and many tiny ones. Even
    // allowing for partial batches and main-file reads, calls should drop sharply.
    if (i % 2) assert(reads <= Math.ceil(count / 32) + 8, "Too many index reads");
    else assert(reads >= count, "Expected the unbatched reference build first");
    return new Map(Object.entries(metrics).map(([name, medianMs]) => [name, { medianMs }]));
  }) : files.map(read);
  const names = [...runs[0].keys()].sort();
  for (const result of runs) {
    assert.deepEqual([...result.keys()].sort(), names, "Workloads differ");
    for (const name of names) {
      assert.equal(result.get(name).samplesMs?.length, runs[0].get(name).samplesMs?.length, "Sample counts differ for " + name);
    }
  }
  const failed = [];
  for (const [name, min] of Object.entries(floors[suite])) {
    if (!ui) assert(runs[0].get(name)?.samplesMs?.length >= 5, "Missing workload or samples for " + name);
    const times = runs.map(r => r.get(name).medianMs);
    const before = median(times.filter((_, i) => i % 2 === 0));
    const after = median(times.filter((_, i) => i % 2 === 1));
    assert(before > 0 && after > 0, "Timer resolution too low for " + name);
    const gain = before / after;
    console.log(`${name}: ${before.toFixed(4)} → ${after.toFixed(4)} ms (${gain.toFixed(2)}x, minimum ${min}x)`);
    if (gain < min) failed.push(name);
  }
  assert.deepEqual(failed, [], "Below performance floor for " + failed.join(", "));
}
