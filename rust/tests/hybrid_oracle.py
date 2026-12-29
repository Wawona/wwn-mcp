"""Cross-language hashing oracle + bounded synthetic subprocess timings.

Run with built Rust binary; uses committed Python public Store.search (brute
force) and _fmt, with original Embedder._hash_embed forced and no model loads.
No external package, index, network or user data required.
"""
import array
import ast
import json
from pathlib import Path
import sqlite3
import subprocess
import sys
import tempfile
import time
from types import SimpleNamespace

root=Path(__file__).resolve().parents[2]
sys.path.insert(0,str(root/"src"))
from wwn_mcp.embed import Embedder
from wwn_mcp.store import Store
from wwn_mcp.server import _fmt

# Use the exact reference algorithm but explicitly prevent any model import.
Embedder._try_fastembed=lambda self: None
MODEL="BAAI/bge-small-en-v1.5"
DIM=384


def main(binary):
    with tempfile.TemporaryDirectory() as directory:
        base=Path(directory)
        (base/"corpus.toml").write_text('[[source]]\nname="wawona"\nproject="wawona"\nkind="local"\npath="."\n[[source]]\nname="wwn-knowledge-example"\nproject="knowledge"\nkind="local"\npath="."\n')
        projects=["ios-shell","weston","iland","waypipe","coreutils","niri","kmscube","ssh"]
        with (base/"corpus.toml").open("a") as manifest:
            for project in projects:
                manifest.write(f'[[source]]\nname="{project}"\nproject="{project}"\nkind="local"\npath="."\n')
        db=sqlite3.connect(base/"index.sqlite")
        db.row_factory=sqlite3.Row
        db.executescript("""
          CREATE TABLE chunks(rowid INTEGER PRIMARY KEY AUTOINCREMENT,chunk_id TEXT UNIQUE NOT NULL,project TEXT,source TEXT,path TEXT,kind TEXT,lang TEXT,title TEXT,text TEXT,start_line INTEGER,end_line INTEGER,url TEXT,license TEXT,tags TEXT,embedding BLOB);
          CREATE TABLE meta(key TEXT PRIMARY KEY,value TEXT);
          CREATE VIRTUAL TABLE chunks_fts USING fts5(chunk_id UNINDEXED,title,text);
        """)
        db.executemany("INSERT INTO meta VALUES(?,?)",[("embed_backend","hashing"),("embed_model",MODEL),("embed_dim",str(DIM)),("embed_version","python-md5-ascii-lower-l2-v1"),("embed_format","f32-le")])
        embed=Embedder(MODEL,DIM)
        rows=[
            ("wawona","wawona","docs/guide.md","docs","markdown","Alpha guide","alpha alpha frame surface wl_shm"),
            ("wawona","wawona","src/alpha.rs","code","rust","Alpha implementation","alpha code wl_shm surface"),
            ("wawona","wawona","docs/agent-rules/one.md","docs","markdown","Rule","alpha beta code"),
            ("knowledge","wwn-knowledge-example","knowledge/architecture.md","docs","markdown","Architecture","Wayland compositor protocol bridge surface"),
            ("wawona","wawona","AGENTS.md","docs","markdown","Guide","alpha beta code"),
            ("wawona","wawona","src/zero.rs","code","rust","Zero","東京☃"),
            ("wawona","wawona","src/beta.rs","code","rust","Beta","beta under_score"),
            ("wawona","wawona","src/unicode.rs","code","rust","Unicode","café K İ façade"),
            ("wawona","wawona","docs/tie.md","docs","markdown","Tie","beta under_score"),
        ]
        # Architecture deduplication by citation, not chunk identifier.
        rows += [("wawona","wawona","docs/guide.md","docs","markdown","Duplicate guide","alpha frame surface wl_shm")]
        for project in projects:
            rows.append((project,project,f"{project}/docs/architecture.md","docs","markdown",
                         f"{project} Architecture","Wayland compositor protocol bridge surface"))
        rows += [
            ("wawona","wawona","protocols/wayland.xml","protocol","xml","wl_surface","protocol wayland :: interface wl_surface"),
            ("wawona","wawona","protocols/wayland.xml","protocol","xml","wl_compositor","protocol wayland :: interface wl_compositor"),
            ("waypipe","waypipe","protocols/extension.xml","protocol","xml","xdg_surface","protocol xdg_shell :: interface xdg_surface"),
            ("wawona","wawona","protocols/untagged.xml","protocol","xml","example","protocol example :: interface example")]
        for i in range(512):
            rows.append(("wawona","wawona",f"sample/{i:04}.md","docs","markdown",f"Sample {i}","sample output synthetic fixture term"+str(i%17)))
        for i,(project,source,path,kind,lang,title,body) in enumerate(rows):
            ident=f"ch-{i:04}"
            vec=array.array("f",embed._hash_embed(body))
            if sys.byteorder!="little": vec.byteswap()
            tags={}
            if kind=="protocol":
                tags={"protocol":body.split()[1],"interface":title}
                if title!="example":
                    tags["stability"]="staging" if title=="xdg_surface" else "stable"
            db.execute("INSERT INTO chunks(chunk_id,project,source,path,kind,lang,title,text,start_line,end_line,url,license,tags,embedding) VALUES(?,?,?,?,?,?,?,?,1,1,NULL,'MIT',?,?)",
                (ident,project,source,path,kind,lang,title,body,json.dumps(tags),vec.tobytes()))
            db.execute("INSERT INTO chunks_fts VALUES(?,?,?)",(ident,title,body))
        db.commit()
        oracle=Store.__new__(Store);oracle.db=db;oracle.dim=DIM;oracle._vec=False
        oracle.settings=SimpleNamespace(model_name=MODEL)
        queries=[
            {"query":"alpha"},{"query":"wayland surface"},{"query":"wl_shm","kind":"code","lang":"rust"},
            {"query":"beta","top_k":4},{"query":"alpha beta","kind":"docs"},
            {"query":"architecture","project":"knowledge"},{"query":"東京☃"},{"query":""},
            {"query":"café K İ façade"},{"query":"alpha\" NEAR(beta) *"},{"query":"under_score"},
            {"query":"frame","project":"wawona","top_k":1},{"query":"unknown","project":"missing"},
            {"query":"sample term3","top_k":12},{"query":"alpha","kind":"code","top_k":5},
            {"query":"alpha"}
        ]
        calls=[("search",q,_fmt(oracle.search(**q))) for q in queries]
        # Compile the actual nested reference tool bodies without loading
        # FastMCP or starting the Python server. Decorators are transport only.
        server_ast=ast.parse((root/"src/wwn_mcp/server.py").read_text())
        public=next(n for n in server_ast.body if isinstance(n,ast.FunctionDef) and n.name=="build_server")
        ns={"store":oracle,"_fmt":_fmt}
        aliases=["search_docs","search_code","find_symbol","get_architecture","list_protocols","get_protocol"]
        for n in public.body:
            if isinstance(n,ast.FunctionDef) and n.name in aliases:
                n.decorator_list=[]
                exec(compile(ast.Module(body=[n],type_ignores=[]),"<public-tool-oracle>","exec"),ns)
        typed_queries=[
            ("search_docs",{"query":"alpha"}),
            ("search_docs",{"query":"wayland","project":"iland","top_k":3}),
            ("search_code",{"query":"wl_shm","lang":"rust"}),
            ("find_symbol",{"name":"alpha"}),
            ("find_symbol",{"name":"beta","project":"wawona","top_k":1}),
            ("get_architecture",{"topic":"architecture"}),
            ("get_architecture",{"topic":"bridge surface","top_k":15}),
            ("get_architecture",{"topic":"alpha frame","top_k":8}),
            ("get_architecture",{"topic":"alpha frame","top_k":1}),
            ("get_architecture",{"topic":"東京☃","top_k":32}),
            ("list_protocols",{}),
            ("list_protocols",{"family":"stable"}),
            ("list_protocols",{"stability":"staging"}),
            ("list_protocols",{"family":"stable","stability":"staging"}),
            ("list_protocols",{"family":""}),
            ("get_protocol",{"name":"wayland"}),
            ("get_protocol",{"name":"wl_surface"}),
            ("get_protocol",{"name":"xdg_shell"}),
            ("get_protocol",{"name":"example"}),
            ("get_protocol",{"name":"unknown"}),
        ]
        for name,args in typed_queries:
            calls.append((name,args,ns[name](**args)))
        db.close()
        proc=subprocess.Popen([str(binary),"--data-dir",str(base),"--manifest",str(base/"corpus.toml"),"serve"],
            stdin=subprocess.PIPE,stdout=subprocess.PIPE,stderr=subprocess.PIPE,text=True,env={},cwd=base)
        def send(frame):
            proc.stdin.write(json.dumps(frame)+"\n");proc.stdin.flush()
        send({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"hashing-oracle","version":"1"}}})
        assert json.loads(proc.stdout.readline())["result"]["protocolVersion"]=="2025-11-25"
        send({"jsonrpc":"2.0","method":"notifications/initialized"})
        elapsed=[]
        for i,(name,args,expected) in enumerate(calls,2):
            before=time.perf_counter()
            send({"jsonrpc":"2.0","id":i,"method":"tools/call","params":{"name":name,"arguments":args}})
            reply=json.loads(proc.stdout.readline())
            elapsed.append((time.perf_counter()-before)*1000)
            assert reply["result"]["isError"] is False,reply
            result=json.loads(reply["result"]["content"][0]["text"])
            assert result==expected,(args,result,expected)
            print("PASS",name,repr(args),f"{elapsed[-1]:.2f}ms",[r.get("path",r.get("protocol")) for r in result])
        proc.stdin.close()
        assert proc.wait(timeout=5)==0,proc.stderr.read()
        warm=sorted(elapsed[1:len(queries)])
        print(f"{len(queries)}/{len(queries)} public Python hashing hybrid oracle queries matched (exact _fmt outputs), {len(rows)} chunks, dim={DIM}")
        print(f"{len(typed_queries)}/{len(typed_queries)} exact public Python typed tool results matched")
        print(f"first including admission {elapsed[0]:.2f}ms; warm median {warm[len(warm)//2]:.2f}ms; warm max {warm[-1]:.2f}ms; synthetic only")
if __name__=="__main__":
    main(Path(sys.argv[1]).resolve())
