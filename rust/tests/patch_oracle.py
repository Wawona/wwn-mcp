"""Public Python patch generator/lookup oracle; synthetic roots exclusively.

Build a sealed inventory using the checked-in Python generator and verify
actual Rust MCP list/get/resource results. No network, model, local repos,
legacy runtime launcher, or external package is required.
"""
import ast
import json
from pathlib import Path
import subprocess
import sys
import tempfile
from types import SimpleNamespace

root=Path(__file__).resolve().parents[2]
sys.path.insert(0,str(root/"src"))
from wwn_mcp.corpus import load_sources
from wwn_mcp.patches import generate_inventory


def main(binary):
    with tempfile.TemporaryDirectory() as directory:
        base=Path(directory)
        source_layouts={
            "wawona":{
                "libs/zsh/macos.nix":"postPatch = '' substituteInPlace foo '';",
                "libs/zsh/fix.patch":"synthetic patch",
                "clients/foot/ios.nix":"prePatch = '' patch foo '';",
                "clients/foot/patch-foo.sh":"synthetic patch script",
                "libs/pixman/linux.nix":"postPatch = '' substituteInPlace foo '';",
                "libs/plain/linux.nix":"# unpatched recipe",
            },
            "wwn-zsh":{
                "libs/zsh/ios.nix":"postPatch = '' substituteInPlace foo '';",
                "libs/zsh/zsh-patched-src.nix":"# patched source recipe",
                "libs/zsh/Cargo.lock.patched":"synthetic lock patch",
            },
            "wwn-toolchain":{
                "libs/pixman/android.nix":"patchPhase = '' patch foo '';",
                "libs/pixman/patch-fix.py":"# synthetic patch tool",
            },
            "iLand":{"libs/mesa/ios.nix":"substituteInPlace foo"},
        }
        manifest=base/"corpus.toml"
        with manifest.open("w") as out:
            for name,layout in source_layouts.items():
                out.write(f'[[source]]\nname="{name}"\nproject="wawona"\nkind="local"\npath="{name}"\n')
                for relative,content in layout.items():
                    dest=base/name/"dependencies"/relative
                    dest.parent.mkdir(parents=True,exist_ok=True)
                    dest.write_text(content)
        # These are the only possible roots; every one exists, so the legacy
        # generator never takes its sibling checkout fallback.
        settings=SimpleNamespace(data_dir=base,corpus_dir=base/"corpus",corpus_manifest=manifest)
        generated=generate_inventory(settings,load_sources(manifest))
        assert generated["count"]==6,generated
        frozen=(base/"patch_inventory.json").read_bytes()
        # Execute actual public nested tool bodies sans transport decorators.
        tree=ast.parse((root/"src/wwn_mcp/server.py").read_text())
        public=next(n for n in tree.body if isinstance(n,ast.FunctionDef) and n.name=="build_server")
        from wwn_mcp.patches import load_inventory
        ns={"__name__":"wwn_mcp.server","settings":settings,"load_inventory":load_inventory}
        for n in public.body:
            if isinstance(n,ast.FunctionDef) and n.name in ["list_patches","get_patch","patches_resource"]:
                n.decorator_list=[]
                exec(compile(ast.Module(body=[n],type_ignores=[]),"<public-patch-oracle>","exec"),ns)
        calls=[("list_patches",{},ns["list_patches"]())]
        for name in ["wwn-zsh/libs/zsh","wwn-zsh/zsh","zsh","libs/zsh","foot","clients/foot",
                     "wawona/clients/foot","pixman","wwn-toolchain/pixman","mesa","iLand/mesa","unknown","wawona/zsh"]:
            calls.append(("get_patch",{"software":name},ns["get_patch"](name)))
        frames=[{"jsonrpc":"2.0","id":1,"method":"initialize","params":{
            "protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"patch-oracle","version":"1"}}},
            {"jsonrpc":"2.0","method":"notifications/initialized"}]
        for i,(name,args,_) in enumerate(calls,2):
            frames.append({"jsonrpc":"2.0","id":i,"method":"tools/call","params":{"name":name,"arguments":args}})
        frames.append({"jsonrpc":"2.0","id":len(calls)+2,"method":"resources/read","params":{"uri":"wwn://patches"}})
        result=subprocess.run([str(binary),"--data-dir",str(base),"--manifest",str(manifest),"serve"],
            input="".join(json.dumps(v)+"\n" for v in frames),encoding="utf-8",capture_output=True,check=True,cwd=base,env={})
        responses=[json.loads(line) for line in result.stdout.splitlines()]
        assert len(responses)==len(calls)+2
        for (name,args,expected),response in zip(calls,responses[1:-1]):
            assert response["result"]["isError"] is False,response
            actual=json.loads(response["result"]["content"][0]["text"])
            assert actual==expected,(name,args,actual,expected)
            print("PASS",name,args)
        actual=json.loads(responses[-1]["result"]["contents"][0]["text"])
        assert actual==json.loads(ns["patches_resource"]()),(actual,generated)
        print("PASS resource wwn://patches")
        assert frozen==(base/"patch_inventory.json").read_bytes()
        assert not (base/"index.sqlite").exists()
        print(f"{len(calls)+1}/{len(calls)+1} public Python patch tool/resource comparisons matched; {generated['count']} generated entries, {len(source_layouts)} synthetic repos")
if __name__=="__main__":
    main(Path(sys.argv[1]).resolve())
