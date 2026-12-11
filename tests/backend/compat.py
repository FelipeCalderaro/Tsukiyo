#!/usr/bin/env python3
"""Phase 0 compatibility probe (SPEC §7.5): run one extension APK end to end through a running Suwayomi.

usage: compat.py STORE_INDEX_URL PKG_NAME QUERY [--backend http://127.0.0.1:4567]
Prints one markdown row for a local, git-ignored *-report.md (it names sources; don't commit it). Exit 1 if any step failed.
"""
import argparse, json, sys, time, urllib.request

ap = argparse.ArgumentParser()
ap.add_argument("store"); ap.add_argument("pkg"); ap.add_argument("query")
ap.add_argument("--backend", default="http://127.0.0.1:4567")
a = ap.parse_args()


def gql(query, **variables):
    req = urllib.request.Request(a.backend + "/api/graphql", json.dumps({"query": query, "variables": variables}).encode(),
                                 {"content-type": "application/json"})
    with urllib.request.urlopen(req, timeout=120) as r:
        d = json.load(r)
    if d.get("errors"):
        raise RuntimeError(d["errors"][0]["message"])
    return d["data"]


def get(url):
    with urllib.request.urlopen(a.backend + url if url.startswith("/") else url, timeout=120) as r:
        return r.read()


IMAGE_MAGIC = (b"\xff\xd8\xff", b"\x89PNG", b"GIF8")  # + WEBP and ftyp (avif) checked by offset below
res, ctx = {}, {}


def step(name, fn):
    if any(v.startswith("FAIL") or v == "skipped" for v in res.values()):
        res[name] = "skipped"; return
    try:
        res[name] = "ok " + (fn() or "")
    except Exception as e:
        res[name] = f"FAIL {type(e).__name__}: {e}"[:160]


def install():
    try:
        gql("mutation($u:String!){addExtensionStore(input:{indexUrl:$u}){clientMutationId}}", u=a.store)
    except RuntimeError as e:
        if "exist" not in str(e).lower():
            raise
    gql("mutation{fetchExtensions(input:{}){clientMutationId}}")
    ext = gql("query($p:String!){extension(pkgName:$p){versionName isInstalled hasUpdate storeIndexUrl}}", p=a.pkg)["extension"]
    ctx["version"] = ext["versionName"]
    if not ext["isInstalled"]:
        gql("mutation($p:String!){updateExtension(input:{id:$p,patch:{install:true}}){clientMutationId}}", p=a.pkg)


def load_source():
    nodes = gql("query($p:String!){extension(pkgName:$p){source{nodes{id name lang}}}}", p=a.pkg)["extension"]["source"]["nodes"]
    assert nodes, "extension installed but exposes no sources (class loading?)"
    ctx["source"] = nodes[0]["id"]
    return f"{len(nodes)} source(s), using {nodes[0]['name']} [{nodes[0]['lang']}]"


def search():
    m = gql("mutation($s:LongString!,$q:String){fetchSourceManga(input:{source:$s,type:SEARCH,page:1,query:$q}){hasNextPage mangas{id title}}}",
            s=ctx["source"], q=a.query)["fetchSourceManga"]
    assert m["mangas"], "no results"
    ctx["manga"] = m["mangas"][0]["id"]
    return f"{len(m['mangas'])} results, next={m['hasNextPage']}"


def details():
    d = gql("mutation($i:Int!){fetchMangaAndChapters(input:{id:$i,fetchManga:true,fetchChapters:true}){manga{title} chapters{id name}}}",
            i=ctx["manga"])["fetchMangaAndChapters"]
    assert d["chapters"], "no chapters"
    ctx["chapter"] = d["chapters"][-1]["id"]  # newest in v2.4.2373 (sourceOrder asc); order is source-defined (SPEC §6.5)
    return f"'{d['manga']['title']}', {len(d['chapters'])} chapters"


def pages():
    p = gql("mutation($c:Int!){fetchChapterPages(input:{chapterId:$c}){pages}}", c=ctx["chapter"])["fetchChapterPages"]["pages"]
    assert p, "no pages"
    ctx["pages"] = p
    return f"{len(p)} pages"


def image():
    b = get(ctx["pages"][0])
    assert b.startswith(IMAGE_MAGIC) or b[8:12] == b"WEBP" or b[4:8] == b"ftyp", f"not an image: {b[:16]!r}"
    return f"{len(b)} bytes"


def download():
    gql("mutation($c:Int!){enqueueChapterDownload(input:{id:$c}){clientMutationId}}", c=ctx["chapter"])
    try:  # times out (30s) if the chapter finishes before the downloader reports STARTED; the poll below is the real check
        gql("mutation{startDownloader(input:{}){clientMutationId}}")
    except RuntimeError as e:
        if "Timed out" not in str(e):
            raise
    for _ in range(90):
        if gql("query($c:Int!){chapter(id:$c){isDownloaded}}", c=ctx["chapter"])["chapter"]["isDownloaded"]:
            return ""
        time.sleep(2)
    raise TimeoutError("not downloaded after 180s")


for name, fn in [("install", install), ("classload", load_source), ("search", search), ("details+chapters", details),
                 ("pages", pages), ("image", image), ("download", download)]:
    step(name, fn)

print(f"| {a.pkg} | {ctx.get('version', '?')} | {a.store} | " + " | ".join(res.values()) + " |")
sys.exit(any(not v.startswith("ok") for v in res.values()))
