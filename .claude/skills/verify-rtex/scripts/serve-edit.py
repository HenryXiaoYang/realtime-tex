#!/usr/bin/env python3
"""serve-edit.py RUN_ID [--find TEXT] [--text TEXT] [--reopen] [--export FILE] — drive `rtex serve` the way an editor does.

Opens a session on the run's project, waits for the first settled layout, inserts --text after
the first occurrence of --find in main.tex, then waits for the live ParagraphUpdate, requests a layout and waits
for it. Writes transcript.jsonl (every event, display lists reduced to counts) and
live-edit.json (the verdict) to build/verify-evidence/RUN_ID/. Exit 0 only when the live rows are `ok` and the
converged layout has the same rows, glyph for glyph.
Each call starts from an empty session folder. --reopen keeps the last call's and edits on the layout restored
from it. --export writes the edited buffer to a PDF before the session ends."""
import argparse, json, os, queue, shutil, subprocess, sys, threading, time

ap = argparse.ArgumentParser()
ap.add_argument("run")
ap.add_argument("--find", default="\n\n")
ap.add_argument("--text", default=" verified")
ap.add_argument("--reopen", action="store_true")
ap.add_argument("--export", metavar="FILE")
a = ap.parse_args()
root = subprocess.check_output(["git", "rev-parse", "--show-toplevel"], text=True).strip()
scratch, evidence = f"{root}/build/verify-run/{a.run}", f"{root}/build/verify-evidence/{a.run}"
project = f"{scratch}/project"
src = open(f"{project}/main.tex", "rb").read()  # edit offsets are bytes
find = a.find.encode()
# the default lands at the start of a paragraph in the middle of the book
at = src.index(find, len(src) // 2 if a.find == "\n\n" else 0) + len(find)
if not a.reopen: shutil.rmtree(f"{scratch}/session", ignore_errors=True)

p = subprocess.Popen([f"{root}/target/release/rtex", "serve", "--project", project, "--build", f"{scratch}/session"],
                     stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=open(f"{evidence}/serve.stderr.txt", "w"), text=True, bufsize=1)
open(f"{scratch}/serve.pid", "w").write(str(p.pid))
q = queue.Queue()
threading.Thread(target=lambda: [q.put(l) for l in p.stdout], daemon=True).start()
log = open(f"{evidence}/transcript.jsonl", "w")
t0 = time.monotonic()

def slim(m):
    def dl(d):
        return {"kind": d.get("kind"), "lines": len(d.get("lines", [])), "glyphs": sum(1 for l in d.get("lines", []) for i in l.get("items", []) if i and i[0] == "g"), "flags": d.get("flags")}
    m = dict(m)
    if "dl" in m: m["dl"] = dl(m["dl"])
    if "pages_changed" in m: m["pages_changed"] = [{"page": pg["page"], "exact": pg["exact"], "dl": dl(pg["dl"])} for pg in m["pages_changed"]]
    for k in ("placements", "eligible_paragraphs"):
        if k in m: m[k] = len(m[k])
    return m

def wait(pred, what, timeout=180):
    end = time.monotonic() + timeout
    while time.monotonic() < end:
        try: line = q.get(timeout=1)
        except queue.Empty: continue
        m = json.loads(line)
        s = slim(m)
        log.write(json.dumps({"t": round(time.monotonic() - t0, 3), **s}) + "\n"); log.flush()
        if m.get("reply") == "error": fail(f"serve error: {m.get('message')}")
        if pred(m): return m
    fail(f"timeout waiting for {what}")

def fail(why):
    json.dump({"ok": False, "why": why}, open(f"{evidence}/live-edit.json", "w"), indent=1)
    p.kill(); os.remove(f"{scratch}/serve.pid"); print("FAIL:", why); sys.exit(1)

def send(o):
    log.write(json.dumps({"t": round(time.monotonic() - t0, 3), "sent": o}) + "\n")
    p.stdin.write(json.dumps(o) + "\n"); p.stdin.flush()

def rows(lines):
    """The glyphs of each row: character, x from the row's start, y from its baseline, size."""
    return [[(i[2], i[4] - l["x"], i[5] - l["y"], i[6]) for i in l["items"] if i[0] == "g"] for l in lines]

def layout_rows(lay, par_id):
    """The unit's rows on the layout's changed pages, found by their baselines; None when it has no placement there."""
    frags = next((pl["fragments"] for pl in lay["placements"] if pl["par_id"] == par_id), None)
    pages = {pg["page"]: pg["dl"]["lines"] for pg in lay["pages_changed"]}
    if not frags or any(f["page"] not in pages for f in frags): return None
    return rows([l for f in frags for x, y in zip(f["xs"], f["baselines"]) for l in pages[f["page"]] if (l["x"], l["y"]) == (x, y)])

# After a layout with compile errors ("Converging") no pass follows, but one does after a "Stale" layout (the text was
# edited meanwhile) and after one with the reason "another pass is running".
def settled(m):
    if m.get("event") != "LayoutUpdate" or m["restored"]: return False
    c = m["convergence"]
    return c["state"] in ("Converged", "PassLimitReached") or (
        m["compile"]["state"] != "Ok" and c["state"] == "Converging" and "another pass is running" not in c["reasons"])
first = wait((lambda m: m.get("event") == "LayoutUpdate") if a.reopen else settled, "the first layout")
if a.reopen and not first["restored"]: fail("no layout was restored")
send({"cmd": "edit", "path": "main.tex", "start": at, "end": at, "text": a.text})
reply = wait(lambda m: m.get("reply") == "edit", "the edit reply")
verdict = {"edit_at_byte": at, "inserted": a.text, "first_layout": {k: first[k] for k in ("pages_total", "passes", "restored", "wall_ms")}, "routed": reply["result"]["routed"], "reasons": reply["result"]["reasons"]}
if reply["result"]["routed"] == "fast":
    par = wait(lambda m: m.get("event") in ("ParagraphUpdate", "BackgroundScheduled"), "the ParagraphUpdate", 30)
    if par["event"] != "ParagraphUpdate": fail(f"the engine handed the edit to the background: {par['reasons']}")
    verdict["paragraph"] = {"status": par["status"], "lines": len(par["dl"]["lines"]), "glyphs": sum(map(len, rows(par["dl"]["lines"]))), "engine_ms": par["timing"]["total_us"] / 1e3,
                            "pagination_stale": par["pagination_stale"], "context_stale": par["context_stale"]}
# a plain edit that keeps the row count gets no pass of its own: ask for one
send({"cmd": "request_layout"})
lay = wait(lambda m: settled(m) and m["versions"]["source_revision"] >= reply["result"]["source_revision"], "the layout after the edit")
verdict["layout_after"] = {"compile": lay["compile"]["state"], "state": lay["convergence"]["state"], "pages_changed": [pg["page"] for pg in lay["pages_changed"]], "wall_ms": lay["wall_ms"]}
if "paragraph" in verdict: verdict["paragraph"]["equals_layout"] = rows(par["dl"]["lines"]) == layout_rows(lay, par["par_id"])
if a.export:
    send({"cmd": "export_pdf", "out": os.path.abspath(a.export)})
    ex = wait(lambda m: m.get("event") == "PdfExported", "PdfExported")
    verdict["export"] = {**{k: ex[k] for k in ("path", "status", "converged", "passes")}, "disk_unchanged": open(f"{project}/main.tex", "rb").read() == src}
send({"cmd": "quit"})
p.wait(timeout=30)
os.remove(f"{scratch}/serve.pid")
live = verdict.get("paragraph", {})
verdict["ok"] = live.get("status") == "ok" and live["glyphs"] > 0 and live["equals_layout"] and lay["compile"]["state"] == "Ok" and lay["convergence"]["state"] == "Converged"
if a.export: verdict["ok"] = verdict["ok"] and bool(ex["path"]) and ex["status"]["state"] == "Ok" and ex["converged"] and verdict["export"]["disk_unchanged"]
json.dump(verdict, open(f"{evidence}/live-edit.json", "w"), indent=1)
print(json.dumps(verdict))
sys.exit(0 if verdict["ok"] else 1)
