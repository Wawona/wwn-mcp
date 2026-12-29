"""Actual public Python _index_source and Rust CLI writer parity oracle.

All explicit paths and output directories are synthetic. No model, native
vector extension, downloader, implicit corpus discovery or private data.
"""
import json
from pathlib import Path
import sqlite3
import subprocess
import sys
import tempfile
from types import SimpleNamespace

root=Path(__file__).resolve().parents[2]
sys.path.insert(0,str(root/"src"))
from wwn_mcp.corpus import load_sources
from wwn_mcp.embed import Embedder
from wwn_mcp.index import _index_source
from wwn_mcp.store import Store
from wwn_mcp.server import _fmt

Embedder._try_fastembed=lambda self:None
DIM=384
MODEL="BAAI/bge-small-en-v1.5"

def main(binary):
    with tempfile.TemporaryDirectory() as directory:
        base=Path(directory);source=base/"source";source.mkdir()
        output=base/"rust-snapshot";output.mkdir()
        files={
            "guide.md":"# Alpha\nGUI surface café\n\n## Beta\nWayland frame scheduling\n## Gamma\nUnicode K\n",
            "main.rs":"// header imports\n"+"\n".join(f"// line {i}" for i in range(32))+"\npub async fn alpha() {\n"+"\n".join(f"  // frame {i}" for i in range(31))+"\n}\nstruct Beta {}\nfn gamma() {}\n",
            "plain.txt":"\r\n"+"\r".join(f"line {i} alpha" for i in range(75))+"\r",
            "wayland.xml":'<protocol name="wayland">\n<interface name="wl_surface" version="6">\n<description summary="Surface">Buffer commit</description>\n<request name="attach"><description summary="Set buffer"/></request>\n<event name="enter"/>\n<enum name="error"><description summary="Errors"/></enum>\n</interface>\n<interface name="wl_compositor" version="6"><request name="create_surface"/></interface>\n</protocol>\n',
            "other.xml":"<not_protocol><element/></not_protocol>\n",
            "malformed.xml":"<protocol\n",
            "fix.patch":"--- a/alpha\r\n+++ b/alpha\r\n-old\r\n+new\r\n",
            "data.json":'{ "alpha": "beta" }\n',
            "empty.txt":" \n",
        }
        for name,text in files.items():(source/name).write_bytes(text.encode())
        (source/"unlisted.md").write_text("SYNTHETIC-UNLISTED-SENTINEL")
        manifest=base/"corpus.toml"
        manifest.write_text('[[source]]\nname="fixture"\nproject="wawona"\nkind="local"\npath="source"\nstability="stable"\nlicense="MIT"\nplatform=["all","linux"]\ninclude='+json.dumps(list(files))+"\n")
        model=Embedder(MODEL,DIM)
        oracle=Store.__new__(Store)
        oracle.db=sqlite3.connect(base/"python.sqlite")
        oracle.db.row_factory=sqlite3.Row
        oracle._vec=False;oracle.dim=DIM;oracle.settings=SimpleNamespace(model_name=MODEL)
        oracle._ensure_schema()
        tally=_index_source(oracle,model,load_sources(manifest)[0],source)
        run=subprocess.run([str(binary),"--data-dir",str(output),"--manifest",str(manifest),"index"],
                           capture_output=True,text=True,check=True,env={},cwd=base)
        receipt=json.loads(run.stdout);assert receipt["chunks"]==tally["added"],(receipt,tally)
        with sqlite3.connect(f"file:{output/'index.sqlite'}?mode=ro",uri=True) as actual:
            actual.row_factory=sqlite3.Row
            columns="chunk_id,project,source,path,kind,lang,title,text,start_line,end_line,url,license,tags,content_hash,embedding"
            expected=[dict(row) for row in oracle.db.execute(f"SELECT {columns} FROM chunks ORDER BY chunk_id")]
            result=[dict(row) for row in actual.execute(f"SELECT {columns} FROM chunks ORDER BY chunk_id")]
            for row in expected+result:row["tags"]=json.loads(row["tags"])
            assert result==expected,[(a["path"],a,b) for a,b in zip(result,expected) if a!=b]
            assert [tuple(r) for r in actual.execute("SELECT chunk_id,title,text FROM chunks_fts ORDER BY chunk_id")]==[tuple(r) for r in oracle.db.execute("SELECT chunk_id,title,text FROM chunks_fts ORDER BY chunk_id")]
            meta=dict(actual.execute("SELECT key,value FROM meta"))
            assert meta["embed_backend"]=="hashing" and meta["embed_dim"]==str(DIM) and meta["embed_version"]=="python-md5-ascii-lower-l2-v1" and meta["embed_format"]=="f32-le"
        print(f"PASS exact rows/IDs/content hashes/citations/tags/f32 embeddings and FTS: {len(result)} chunks from {len(files)} literal files")
        queries=[{"query":"alpha"},{"query":"surface","kind":"docs"},{"query":"frame","kind":"code","lang":"rust"},{"query":"wl_surface","kind":"protocol"},{"query":"beta","top_k":3},{"query":"東京"},{"query":"café K"},{"query":"new","kind":"patch"}]
        reference=[_fmt(oracle.search(**q)) for q in queries]
        oracle.db.close()
        frames=[{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"writer-oracle","version":"1"}}},{"jsonrpc":"2.0","method":"notifications/initialized"}]
        for i,q in enumerate(queries,2):frames.append({"jsonrpc":"2.0","id":i,"method":"tools/call","params":{"name":"search","arguments":q}})
        response=subprocess.run([str(binary),"--data-dir",str(output),"--manifest",str(manifest),"serve"],input="".join(json.dumps(v)+"\n" for v in frames),capture_output=True,text=True,check=True,env={},cwd=base)
        answers=[json.loads(s) for s in response.stdout.splitlines()];assert len(answers)==len(queries)+1
        for q,expected,actual in zip(queries,reference,answers[1:]):
            assert actual["result"]["isError"] is False,actual
            received=json.loads(actual["result"]["content"][0]["text"])
            assert received==expected,(q,received,expected)
            print("PASS index->serve",q)
        print(f"{len(queries)}/{len(queries)} exact Python-index vs Rust-index served hybrid results")
if __name__=="__main__":
    main(Path(sys.argv[1]).resolve())
