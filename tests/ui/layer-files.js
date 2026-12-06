// An image's Layers tab: a layer opens a panel of the files it changes, quick
// statuses first, then the classified ones in place.
const R = [];
const t = (name, fn) => { try { fn(); R.push("PASS " + name); } catch (e) { R.push("FAIL " + name + ": " + e.message); } };
const eq = (a, b, m) => { if (JSON.stringify(a) !== JSON.stringify(b)) throw new Error(m + ": got " + JSON.stringify(a) + " want " + JSON.stringify(b)); };
const ID = "sha256:" + "ab".repeat(32), DG = "sha256:" + "11".repeat(32), DG2 = "sha256:" + "22".repeat(32);
kiri.on({ type: "lists", volumes: [], networks: [], containers: [], images: [{ Id: ID, RepoTags: ["app:1"], Size: 5e6, Created: Date.now() / 1000 - 3600 }] });
show("images");
openImage("app:1");
kiri.on({ type: "imagelayers", name: "app:1", images: [{ platform: "linux/arm64", size: 5e6, config: {}, layers: [
  { by: "ADD rootfs", size: 4e6, digest: DG, base: true }, { by: "ENV A=1", empty: true }, { by: "COPY app", size: 1e6, digest: DG2 }] }] });
const rowsOf = () => [...document.querySelectorAll("#content .lf-panel .lf-row")];
const lf = (o) => ({ type: "layerfiles", name: "app:1", digest: DG, prefix: "", truncated: false, classified: false, ...o });
const quick = [
  { path: "etc", size: 300, status: "changed", folded: true, count: 3 },
  { path: "bin/sh", size: 100, status: "changed", folded: false, count: 1 },
  { path: "(metadata)", size: 0, status: "meta", folded: true, count: 0 }];
const layerRow = (d) => document.querySelector(`#content .bl-layer[data-lf="${d}"]`);
t("clicking a layer sends layerfiles classify=0", () => {
  layerRow(DG).click();
  const m = sent.filter((x) => x.cmd === "layerfiles");
  eq([m.length, m[0].source, m[0].id, m[0].prefix, m[0].name], [1, DG, "0", "", "app:1"], "request");
  eq(!!document.querySelector("#content .lf-panel"), true, "panel opens");
});
t("quick reply renders rows with Changed status and Analyzing hint", () => {
  kiri.on(lf({ files: quick }));
  const r = rowsOf();
  eq(r.length, 3, "rows");
  eq(r[0].querySelector(".lf-st").textContent, "Changed", "status");
  eq(r[0].textContent.includes("3 files"), true, "folded count");
  eq(r[2].textContent.includes("0 files"), false, "no count on metadata");
  eq(document.querySelector("#content .lf-panel").textContent.includes("Analyzing…"), true, "hint");
  const m = sent.filter((x) => x.cmd === "layerfiles");
  eq([m.length, m[1].id, m[1].prefix], [2, "1", ""], "classify requested after quick");
});
t("classified reply updates status in place without reordering rows", () => {
  kiri.on(lf({ classified: true, files: [
    { path: "bin/sh", size: 100, status: "modified", folded: false, count: 1 },
    { path: "etc", size: 300, status: "added", folded: true, count: 3 },
    { path: "(metadata)", size: 0, status: "meta", folded: true, count: 0 }] }));
  const r = rowsOf();
  eq(r.map((x) => x.querySelector(".lf-st").textContent), ["Added", "Modified", "Metadata changed"], "statuses, same order");
  eq(document.querySelector("#content .lf-panel").textContent.includes("Analyzing…"), false, "hint gone");
});
t("folded row expands via prefix request", () => {
  const n = sent.length;
  rowsOf()[0].click();
  const m = sent[sent.length - 1];
  eq([sent.length, m.cmd, m.source, m.prefix, m.id], [n + 1, "layerfiles", DG, "etc", "1"], "request");
  kiri.on(lf({ prefix: "etc", classified: true, files: [{ path: "etc/hosts", size: 10, status: "added", folded: false, count: 1 }] }));
  eq(rowsOf().length, 4, "child row shown");
  rowsOf()[0].click();
  eq(rowsOf().length, 3, "collapses again");
});
t("status filter hides non-matching rows; added/modified chips disabled until classified", () => {
  document.querySelector('#content .lf-panel [data-lff="added"]').click();
  eq(rowsOf().map((x) => x.dataset.lfp), ["etc"], "only added");
  document.querySelector('#content .lf-panel [data-lff=""]').click();
  eq(rowsOf().length, 3, "all again");
  layerRow(DG2).click();
  kiri.on(lf({ digest: DG2, files: quick }));
  const p = document.querySelector(`#content .lf-panel[data-key="lf-${DG2}"]`);
  eq(["added", "modified", "removed"].map((s) => p.querySelector(`[data-lff="${s}"]`).disabled), [true, true, false], "chips");
});
t("empty layer row is not clickable", () => {
  const n = sent.length;
  const e = document.querySelector("#content .bl-layer.cfgline");
  eq(e.hasAttribute("data-lf"), false, "no handler");
  e.click();
  eq(sent.length, n, "nothing sent");
});
t("error reply shows layer contents unavailable", () => {
  openImage("app:1");
  kiri.on({ type: "imagelayers", name: "app:1", images: [{ platform: "linux/arm64", size: 5e6, config: {}, layers: [{ by: "COPY app", size: 1e6, digest: DG }] }] });
  delete ui.lf[DG];
  layerRow(DG).click();
  kiri.on({ type: "layerfiles", name: "app:1", digest: DG, prefix: "", classified: false, error: "layer contents unavailable" });
  eq(document.querySelector("#content .lf-panel").textContent.includes("Layer contents unavailable"), true, "message");
});
const fresh = () => {
  openImage("app:1");
  kiri.on({ type: "imagelayers", name: "app:1", images: [{ platform: "linux/arm64", size: 5e6, config: {}, layers: [{ by: "COPY app", size: 1e6, digest: DG }] }] });
  layerRow(DG).click();
};
t("folded dirs named like Object.prototype members expand without throwing", () => {
  fresh();
  const names = ["constructor", "__proto__", "toString"];
  kiri.on(lf({ files: names.map((n) => ({ path: n, size: 1, status: "changed", folded: true, count: 2 })) }));
  eq(rowsOf().length, 3, "rows");
  for (const n of names) {
    const n0 = sent.length;
    document.querySelector(`#content .lf-row[data-lfp="${n}"]`).click();
    eq([sent.length, sent[sent.length - 1].prefix], [n0 + 1, n], "child requested " + n);
    kiri.on(lf({ prefix: n, files: [{ path: n + "/x", size: 1, status: "changed", folded: false, count: 1 }] }));
    eq(document.querySelector(`#content .lf-row[data-lfp="${n}/x"]`) !== null, true, "child shown " + n);
  }
});
t("an error reply with a prefix keeps the rows and shows the error inline", () => {
  fresh();
  kiri.on(lf({ files: quick }));
  rowsOf()[0].click();
  kiri.on(lf({ prefix: "etc", error: "boom" }));
  eq(rowsOf().length, 3, "rows still there");
  eq(document.querySelector("#content .lf-panel").textContent.includes("boom"), true, "inline error");
  rowsOf()[0].click(); rowsOf()[0].click();
  eq(sent[sent.length - 1].prefix, "etc", "retried");
});
t("a panel-level error is cleared and retried when the row is clicked again", () => {
  fresh();
  kiri.on(lf({ error: "layer contents unavailable" }));
  eq(document.querySelector("#content .lf-panel").textContent.includes("Layer contents unavailable"), true, "error");
  layerRow(DG).click(); layerRow(DG).click();
  const n = sent.length;
  eq(sent[n - 1].cmd, "layerfiles", "asked again");
  eq(document.querySelector("#content .lf-panel").textContent.includes("Layer contents unavailable"), false, "cleared");
});
t("a stale reply for another image name is ignored", () => {
  fresh();
  kiri.on(lf({ name: "other:2", files: quick }));
  eq(rowsOf().length, 0, "no rows from another image");
  kiri.on(lf({ files: quick }));
  eq(rowsOf().length, 3, "own reply lands");
});
t("a classify-phase error: no endless Analyzing…, rows stay, re-open re-asks classify", () => {
  fresh();
  kiri.on(lf({ files: quick }));
  kiri.on(lf({ classified: true, error: "layer contents unavailable" }));
  const txt = () => document.querySelector("#content .lf-panel").textContent;
  eq([txt().includes("Analyzing…"), txt().includes("Layer contents unavailable"), rowsOf().length], [false, true, 3], "notice above rows");
  layerRow(DG).click(); layerRow(DG).click();
  const m = sent[sent.length - 1];
  eq([m.cmd, m.id, m.prefix], ["layerfiles", "1", ""], "classify asked again");
  kiri.on(lf({ classified: true, files: [{ path: "etc", size: 300, status: "added", folded: true, count: 3 }] }));
  eq(rowsOf()[0].querySelector(".lf-st").textContent, "Added", "updated");
  eq(document.querySelector('#content .lf-panel [data-lff="added"]').disabled, false, "chip enabled");
});
report(R);
