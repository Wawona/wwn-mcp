"""Optional cross-language public lexical oracle. No package install/model/data.

Run from repository root with the path to the built Rust binary.
Only the reference Store._fts_search method is used, against a synthetic DB.
The Rust candidate's additional stable ID tie-break intentionally differs
from Python's undefined SQL row order for tied BM25 scores.
"""
import json
import math
from pathlib import Path
import sqlite3
import subprocess
import sys
import tempfile

root = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(root / "src"))
from wwn_mcp.store import Store  # noqa: E402


def main(binary):
    with tempfile.TemporaryDirectory() as directory:
        base = Path(directory)
        (base / "corpus.toml").write_text(
            '[[source]]\nname="fixture"\nproject="wawona"\nkind="local"\npath="."\n'
        )
        db = sqlite3.connect(base / "index.sqlite")
        db.row_factory = sqlite3.Row
        db.executescript("""
            CREATE TABLE chunks (chunk_id TEXT UNIQUE NOT NULL, project TEXT,
              source TEXT,path TEXT,kind TEXT,lang TEXT,title TEXT,text TEXT,
              start_line INTEGER,end_line INTEGER,url TEXT);
            CREATE TABLE meta(key TEXT PRIMARY KEY,value TEXT);
            CREATE VIRTUAL TABLE chunks_fts USING fts5(chunk_id UNINDEXED,title,text);
        """)
        docs = [
            ("strong", "alpha alpha", "alpha quick code alpha"),
            ("weak", "other", "alpha code in longer description"),
            ("beta", "Beta", "beta under_score"),
            ("accent", "Café", "façade café"),
            ("unicode", "日本語", "東京"),
        ]
        for ident, title, text in docs:
            db.execute("""INSERT INTO chunks VALUES (?, 'wawona','fixture',?,
                       'docs','markdown',?,?,1,1,NULL)""", (ident, ident+".md", title,text))
            db.execute("INSERT INTO chunks_fts VALUES(?,?,?)", (ident,title,text))
        db.commit()
        oracle = Store.__new__(Store)
        oracle.db = db
        queries = ["alpha","beta","under_score", 'alpha" NEAR(beta) *',
                   "café", "東京☃", "alpha alpha", "other OR unknown",
                   "ALPHA", "beta -alpha", "alpha*","façade"]
        expected = [sorted(oracle._fts_search(q, 32), key=lambda row:(row[1],row[0])) for q in queries]
        db.close()
        frames = [{"jsonrpc":"2.0","id":1,"method":"initialize","params":{
            "protocolVersion":"2025-11-25","capabilities":{},
            "clientInfo":{"name":"public-lexical-oracle","version":"1"}}},
            {"jsonrpc":"2.0","method":"notifications/initialized"}]
        for ident, query in enumerate(queries,2):
            frames.append({"jsonrpc":"2.0","id":ident,"method":"tools/call","params":{
                "name":"search_lexical","arguments":{"query":query,"top_k":32}}})
        result = subprocess.run([str(binary),"--data-dir",str(base),"--manifest",
            str(base / "corpus.toml"),"serve"], input="".join(json.dumps(v)+"\n" for v in frames),
            encoding="utf-8", capture_output=True, check=True, env={}, cwd=base)
        answers = [json.loads(line) for line in result.stdout.splitlines()]
        assert len(answers)==len(queries)+1
        for query, reference, response in zip(queries,expected,answers[1:]):
            assert response["result"]["isError"] is False, response
            actual=json.loads(response["result"]["content"][0]["text"])
            assert [r["chunk_id"] for r in actual]==[cid for cid,_ in reference], (query,actual,reference)
            assert all(math.isclose(r["bm25"],v,rel_tol=1e-12,abs_tol=1e-15)
                       for r,(_,v) in zip(actual,reference)), (query,actual,reference)
            print("PASS",repr(query),[r["chunk_id"] for r in actual])
        print(f"{len(queries)}/{len(queries)} public Python lexical oracle queries matched")


if __name__ == "__main__":
    main(Path(sys.argv[1]).resolve())
