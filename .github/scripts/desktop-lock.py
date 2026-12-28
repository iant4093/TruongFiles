"""Write a temporary audit input using Cargo's resolved Windows and Mac graphs."""

import json
import subprocess
import sys
import tomllib
from pathlib import Path

TARGETS = (
    "x86_64-pc-windows-msvc",
    "aarch64-pc-windows-msvc",
    "aarch64-apple-darwin",
    "x86_64-apple-darwin",
)


def identity(package):
    return package["name"], package["version"], package.get("source")


def resolve_desktop():
    # Use separate graphs so feature resolution on one platform cannot drop
    # a dependency on another. Include build, dev and optional features.
    members = {}
    for target in TARGETS:
        result = subprocess.check_output([
            "cargo", "metadata", "--locked", "--all-features",
            "--format-version", "1", "--filter-platform", target,
        ])
        graph = json.loads(result)
        crates = {p["id"]: identity(p) for p in graph["packages"]}
        nodes = graph["resolve"]["nodes"]
        if not nodes or not set(graph["workspace_members"]) <= {n["id"] for n in nodes}:
            raise ValueError(f"Incomplete Cargo graph for {target}")
        for node in nodes:
            deps = members.setdefault(crates[node["id"]], set())
            deps.update(crates[dep] for dep in node["dependencies"])
        print(f"{target}: {len(nodes)} resolved packages", file=sys.stderr)
    return members


def desktop_lock(lock, members):
    # Preserve Cargo's source IDs and checksums. Require an exact match for
    # every resolved package and edge. Never edit the workspace lockfile.
    packages = {identity(p): p for p in lock["package"]}
    lines = [f'version = {lock["version"]}']
    for key, deps in sorted(members.items()):
        package = packages[key]
        lines.extend(["", "[[package]]"])
        for field in ("name", "version", "source", "checksum"):
            if field in package:
                lines.append(f"{field} = {json.dumps(package[field])}")
        if deps:
            lines.append("dependencies = [")
            for name, version, source in sorted(deps):
                if (name, version, source) not in members:
                    raise ValueError(f"Missing resolved package {name} {version}")
                spec = f"{name} {version}" + (f" ({source})" if source else "")
                lines.append(f" {json.dumps(spec)},")
            lines.append("]")
    output = "\n".join(lines) + "\n"
    if {identity(p) for p in tomllib.loads(output)["package"]} != members.keys():
        raise ValueError("Incomplete desktop lockfile")
    return output


if __name__ == "__main__":
    locked = tomllib.loads(Path("Cargo.lock").read_text(encoding="utf-8"))
    resolved = resolve_desktop()
    print(f"Checking {len(resolved)} distinct desktop packages", file=sys.stderr)
    sys.stdout.write(desktop_lock(locked, resolved))
