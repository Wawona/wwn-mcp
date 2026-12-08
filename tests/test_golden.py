"""Golden retrieval / contributor-tool tests (no network).

Indexes shipped knowledge/ into a temp DB and checks that architecture /
capability questions land on the right projects and tool answers.
"""

from __future__ import annotations

import os
from pathlib import Path

import pytest

REPO = Path(__file__).resolve().parents[1]
SRC = REPO / "src"
import sys

if str(SRC) not in sys.path:
    sys.path.insert(0, str(SRC))


@pytest.fixture()
def knowledge_index(tmp_path: Path):
    os.environ["WWN_MCP_DATA_DIR"] = str(tmp_path / "data")
    os.environ["WWN_MCP_CORPUS_TOML"] = str(REPO / "corpus.toml")
    from wwn_mcp.config import Settings
    from wwn_mcp.index import build_index

    settings = Settings.load()
    settings.ensure_dirs()
    stats = build_index(
        settings,
        only=["wwn-knowledge", "wwn-knowledge-wawona"],
        reset=True,
    )
    assert stats["totals"]["chunks"] > 0
    return settings


def test_contribute_capability_gates():
    from wwn_mcp.contribute import get_capability, where_to_edit, list_repos

    assert get_capability("watchos", "gpu")["state"] == "blocked"
    assert get_capability("tvos", "gpu")["state"] == "planned"
    assert get_capability("visionos", "vm")["state"] == "forbidden"
    assert get_capability("visionos", "container")["state"] == "forbidden"
    assert "fail-closed" in get_capability("visionos", "vm")["note"]
    assert get_capability("tvos", "vm")["state"] == "forbidden"
    assert get_capability("watchos", "vm")["state"] == "forbidden"
    assert get_capability("ios", "swinging_bridge")["state"] == "forbidden"
    assert get_capability("ipados", "anowaw")["state"] == "forbidden"
    ios_desktop = get_capability("ios", "desktop")
    assert ios_desktop["state"] == "forbidden"
    assert "TrollStore" in ios_desktop["note"]
    assert "com.aspauldingcode.Wawona.ModeB" in ios_desktop["note"]
    assert "jailbreak tweak from repo.wawona.io only" not in ios_desktop["note"]
    ipados_desktop = get_capability("ipados", "desktop")
    assert ipados_desktop["state"] == "forbidden"
    assert "TrollStore" in ipados_desktop["note"]
    assert get_capability("macos", "swinging_bridge")["state"] == "planned"
    macos_desktop = get_capability("macos", "desktop")
    assert macos_desktop["state"] == "planned"
    assert "Classic Take Over" in macos_desktop["note"]
    assert get_capability("macos", "desktop_replacement")["state"] == "planned"
    assert where_to_edit("ANGLE ownership")["repo"] == "iLand"
    assert where_to_edit("IPHONEOS_DEPLOYMENT_TARGET")["repo"] == "wwn-toolchain"
    assert where_to_edit("iOS minimum OS version")["repo"] == "wwn-toolchain"
    assert where_to_edit("niri recipe")["repo"] == "repo.wawona.io"
    assert where_to_edit("zsh patch")["repo"] == "wwn-zsh"
    assert where_to_edit("Path B claim-ok")["repo"] == "wwn-iowatchdog"
    assert where_to_edit("igettyd F7 overlay")["repo"] == "wwn-igetty"
    assert where_to_edit("Desktop Replacement Take Over")["repo"] == "Wawona"
    assert where_to_edit("virtual machine engine")["repo"] == "Relay"
    assert where_to_edit("Hypervisor Mode B")["repo"] == "Relay"
    assert where_to_edit("ios hypervisor hvf")["repo"] == "Relay"
    ios_hv = get_capability("ios", "hypervisor")
    assert ios_hv["state"] == "planned"
    assert "16.3.1" in ios_hv["note"]
    assert get_capability("ios", "hvf")["state"] == "planned"
    assert get_capability("macos", "hypervisor")["state"] == "forbidden"
    assert "Virtualization.framework" in get_capability("macos", "hypervisor")["note"]
    assert get_capability("visionos", "hypervisor")["state"] == "forbidden"
    assert "QEMU" not in get_capability("ios", "desktop")["note"]
    assert "Relay" in get_capability("ios", "desktop")["note"]
    repos = {r["repo"] for r in list_repos()}
    assert "Relay" in repos
    assert "wwn-niri" not in repos and "wwn-weston" not in repos and "Wawona" in repos
    assert where_to_edit("weston patch")["repo"] == "repo.wawona.io"
    assert "wwn-igetty" in repos and "wwn-iowatchdog" in repos
    assert "repo.wawona.io" in repos
    assert where_to_edit("repo.wawona.io wasm catalog")["repo"] == "repo.wawona.io"
    assert where_to_edit("sileo deb catalog")["repo"] == "repo.wawona.io"
    assert where_to_edit("termux android sideload debs")["repo"] == "repo.wawona.io"
    assert where_to_edit("repo.wawona.io Cursor agent skills")["repo"] == "repo.wawona.io"
    assert where_to_edit("wawona.io homepage Search packages")["repo"] == "wawona.io"
    assert where_to_edit("wpm install hello")["repo"] == "wwn-wasm"
    assert where_to_edit("n2w build foot")["repo"] == "wasinix"
    assert where_to_edit("nixpkgs2wasi WASI catalog")["repo"] == "wasinix"
    assert where_to_edit("wasixcc grep recipe")["repo"] == "wasinix"
    assert where_to_edit("wasm-packages allowlist.toml")["repo"] == "wasm-packages"
    assert "wasinix" in repos
    assert "wasm-packages" in repos
    assert "nixpkgs2wasi" not in repos


def test_golden_knowledge_search(knowledge_index):
    from wwn_mcp.store import Store

    store = Store(knowledge_index)

    cases = [
        ("repo DAG L0 toolchain", "wawona"),
        ("watchOS GPU blocked", "wawona"),
        ("visionOS VMs planned", "wawona"),
        ("who owns ANGLE", "wawona"),
        ("kmscube must not depend on weston", "wawona"),
        ("waypipe equivalence port fidelity", "wawona"),
        ("Swinging Bridge is not Desktop", "wawona"),
        ("Mode A libiland_userland", "wawona"),
        ("SIP fully disabled csrutil disable Mode B", "wawona"),
        ("Path B claim-ok sticky IOWatchdog", "wawona"),
        ("never kickstart watchdogd after Classic", "wawona"),
        ("Enable Desktop Replacement is not Take Over", "wawona"),
        ("Aqua nested wayland Classic weston drm", "wawona"),
        ("kmscube HUD restore GL attribs", "wawona"),
        ("contribute development branch", "wawona"),
        ("four-state capability gate planned blocked", "wawona"),
        ("TrollStore Mode B Desktop IOMFB", "wawona"),
        ("repo.wawona.io two catalogs never mixed", "wawona"),
    ]
    for query, project in cases:
        hits = store.search(query, kind="docs", project=project, top_k=5)
        assert hits, f"no hits for {query!r}"
        # At least one hit should be curated knowledge
        paths = " ".join(h.path for h in hits)
        assert any(
            x in paths
            for x in (
                "knowledge",
                "wwn-repo-dag",
                "platform-capability",
                "contribute",
                "iland-mode",
                "desktop-replacement",
                "mode-b-watchdog",
                "compositor-backend",
                "host-csd",
                "multi-repo",
                "wwn-repos-catalog",
                "iland-graphics-stack",
                "repo-wawona-io",
            )
        ), f"unexpected paths for {query!r}: {paths}"


def test_cli_bare_defaults_to_serve_help():
    from wwn_mcp.cli import build_parser

    p = build_parser()
    ns = p.parse_args([])
    assert ns.cmd is None  # main() treats None as serve


def test_cli_serve_on_tty_prints_usage(tmp_path, monkeypatch, capsys):
    """Interactive `wwn-mcp` must not start JSON-RPC; print MCP host wiring instead."""
    import wwn_mcp.cli as cli

    monkeypatch.setenv("WWN_MCP_DATA_DIR", str(tmp_path))
    monkeypatch.delenv("WWN_MCP_FORCE_STDIO", raising=False)
    monkeypatch.setattr(cli.sys.stdin, "isatty", lambda: True)
    monkeypatch.setattr(cli.sys.stdout, "isatty", lambda: True)

    rc = cli.main([])
    assert rc == 0
    err = capsys.readouterr().err
    assert "stdio MCP server for AI agents" in err
    assert "host-agnostic" in err
    assert "mcpServers" in err
    assert "context_servers" in err
    assert "Zed" in err
    assert "wwn-mcp -- info" in err or "#wwn-mcp -- info" in err
    assert "Cursor is one client" in err


def test_cli_serve_stdout_tty_only_is_not_interactive(monkeypatch):
    """MCP hosts may leave stdout on a TTY while stdin is a pipe — still serve."""
    import wwn_mcp.cli as cli

    monkeypatch.delenv("WWN_MCP_FORCE_STDIO", raising=False)
    monkeypatch.setattr(cli.sys.stdin, "isatty", lambda: False)
    monkeypatch.setattr(cli.sys.stdout, "isatty", lambda: True)
    assert cli._is_interactive_terminal() is False


def test_is_interactive_respects_force_stdio(monkeypatch):
    import wwn_mcp.cli as cli

    monkeypatch.setattr(cli.sys.stdin, "isatty", lambda: True)
    monkeypatch.setattr(cli.sys.stdout, "isatty", lambda: True)
    monkeypatch.delenv("WWN_MCP_FORCE_STDIO", raising=False)
    assert cli._is_interactive_terminal() is True
    monkeypatch.setenv("WWN_MCP_FORCE_STDIO", "1")
    assert cli._is_interactive_terminal() is False


def test_skip_blank_stdin_filter():
    """Blank lines must not reach JSON-RPC validation."""
    import asyncio

    from wwn_mcp.server import SkipBlankStdin

    class _Mem:
        def __init__(self, text: str):
            self._lines = text.splitlines(keepends=True)

        def __aiter__(self):
            async def _gen():
                for line in self._lines:
                    yield line

            return _gen()

    async def _collect():
        src = _Mem('\n\n{"jsonrpc":"2.0","id":1,"method":"ping"}\n\n')
        kept = [line async for line in SkipBlankStdin(src)]
        assert len(kept) == 1
        assert "ping" in kept[0]

    asyncio.run(_collect())
