"""Optional bounded production-scale synthetic index/query measurement.

No real user corpus, network, model, external Python dependency or launcher.
Defaults to 30,240 chunks / dim384. Run with a release binary path.
macOS /usr/bin/time -l or Linux /usr/bin/time -v captures child peak RSS.
"""
import json
from pathlib import Path
import re
import select
import statistics
import sqlite3
from types import SimpleNamespace
import subprocess
import sys
import tempfile
import time

def timed(binary,*args):
    flags=["-l"] if sys.platform=="darwin" else ["-v"]
    return ["/usr/bin/time",*flags,str(binary),*map(str,args)]

def rss_bytes(report):
    if sys.platform=="darwin":
        pattern=r"(\d+)\s+maximum resident set size"
        multiplier=1
    else:
        pattern=r"Maximum resident set size \(kbytes\):\s*(\d+)"
        multiplier=1024
    found=re.search(pattern,report)
    if found is None:raise RuntimeError("peak RSS measurement missing")
    return int(found.group(1))*multiplier

def main(binary):
    with tempfile.TemporaryDirectory() as directory:
        base=Path(directory)
        source=base/"corpus";source.mkdir()
        output=base/"snapshot";output.mkdir()
        files=[]
        for i in range(378):
            name=f"doc-{i:04}.md";files.append(name)
            (source/name).write_text("".join(f"# Section {i}-{j}\nWayland synthetic descriptor alpha frame{j%11} group{i%7} key{i:04}{j:02}\n" for j in range(80)))
        manifest=base/"manifest.toml"
        manifest.write_text('[[source]]\nname="fixture"\nproject="wawona"\nkind="local"\npath="corpus"\ninclude='+json.dumps(files)+"\n")
        args=["--data-dir",output,"--manifest",manifest]
        start=time.perf_counter()
        built=subprocess.run(timed(binary,*args,"index"),capture_output=True,text=True,timeout=15)
        index_ms=(time.perf_counter()-start)*1000
        assert built.returncode==0,built.stderr
        receipt=json.loads(built.stdout)
        assert receipt["chunks"]==30240,receipt
        print(f"index {receipt['chunks']} chunks, {receipt['files']} files, {receipt['durability']}; {index_ms:.2f}ms peak RSS {rss_bytes(built.stderr)} bytes; DB {(output/'index.sqlite').stat().st_size} bytes")
        # Time the actual server, not Python. First hybrid call includes
        # the immutable FTS+vector admission proofs. Warm calls still scan
        # all certified vectors; no process restart or result cache.
        proc=subprocess.Popen(timed(binary,*args,"serve"),stdin=subprocess.PIPE,stdout=subprocess.PIPE,stderr=subprocess.PIPE, text=True,bufsize=1)
        def write(frame):
            proc.stdin.write(json.dumps(frame)+"\n");proc.stdin.flush()
        def request(frame):
            start=time.perf_counter();write(frame)
            if not select.select([proc.stdout],[],[],10)[0]:
                proc.kill();raise RuntimeError("query response timeout")
            response=json.loads(proc.stdout.readline())
            assert response["id"]==frame["id"],response
            return response,(time.perf_counter()-start)*1000
        try:
            init,_=request({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"capacity-bench","version":"1"}}})
            assert init["result"]["protocolVersion"]=="2025-11-25"
            write({"jsonrpc":"2.0","method":"notifications/initialized"})
            queries=[
                {"query":"key012304","top_k":8},
                {"query":"alpha frame3","top_k":8},
                {"query":"Wayland group5","kind":"docs","top_k":12},
                {"query":"key012304","top_k":8},
                {"query":"alpha frame3","top_k":8},
                {"query":"key000000","top_k":1},
                {"query":"alpha","project":"missing"},
                {"query":"key030031","top_k":5},
                {"query":"key012304","top_k":8},
            ]
            elapsed=[];prior={}
            for i,args in enumerate(queries,2):
                response,ms=request({"jsonrpc":"2.0","id":i,"method":"tools/call","params":{"name":"search","arguments":args}})
                assert response["result"]["isError"] is False,response
                result=json.loads(response["result"]["content"][0]["text"])
                key=json.dumps(args,sort_keys=True)
                if key in prior:assert prior[key]==result
                prior[key]=result
                if args["query"]=="key012304":assert any("key012304" in r["snippet"] for r in result)
                if args.get("project")=="missing":assert not result
                elapsed.append(ms)
                print("query",args,f"{ms:.2f}ms",len(result),"results")
            response,status_ms=request({"jsonrpc":"2.0","id":50,"method":"resources/read","params":{"uri":"wwn://status"}})
            status=json.loads(response["result"]["contents"][0]["text"])
            assert status["chunks"]==30240 and status["by_project"]=={"wawona":30240} and status["by_kind"]=={"docs":30240},status
            assert status["hybrid_search_supported"] is True
            proc.stdin.close();assert proc.wait(timeout=5)==0
            report=proc.stderr.read()
            print(f"queries first/admission {elapsed[0]:.2f}ms; warm median {statistics.median(elapsed[1:]):.2f}ms; warm max {max(elapsed[1:]):.2f}ms; status {status_ms:.2f}ms; server peak RSS {rss_bytes(report)} bytes")
            # Compare two complete reference brute-force searches after
            # the Rust server has exited (not simultaneous memory pressure).
            # No model initialization or private corpus; exact formatted
            # results, not a sample/approximate vector comparison.
            sys.path.insert(0,str(Path(__file__).resolve().parents[2]/"src"))
            from wwn_mcp.embed import Embedder
            from wwn_mcp.store import Store
            from wwn_mcp.server import _fmt
            Embedder._try_fastembed=lambda self:None
            oracle=Store.__new__(Store)
            oracle.db=sqlite3.connect(f"file:{output/'index.sqlite'}?mode=ro&immutable=1",uri=True)
            oracle.db.row_factory=sqlite3.Row
            oracle._vec=False;oracle.dim=384;oracle.settings=SimpleNamespace(model_name="BAAI/bge-small-en-v1.5")
            for args in queries[:2]:
                before=time.perf_counter()
                expected=_fmt(oracle.search(**args))
                assert expected==prior[json.dumps(args,sort_keys=True)],(args,expected,prior[json.dumps(args,sort_keys=True)])
                print("full brute-force Python oracle",args,f"{(time.perf_counter()-before)*1000:.2f}ms","exact")
            oracle.db.close()
            print("2/2 full 30,240-row Python brute-force oracle results matched")
        finally:
            if proc.poll() is None:proc.kill();proc.wait()
if __name__=="__main__":
    main(Path(sys.argv[1]).resolve())
