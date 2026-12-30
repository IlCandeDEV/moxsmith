"""Collect third-party license notices from Cargo's resolved dependency graph."""
import json
import shutil
import sys
from pathlib import Path

metadata = json.loads(Path(sys.argv[1]).read_text())
output = Path(sys.argv[2])
output.mkdir(parents=True, exist_ok=True)
resolved = {node["id"] for node in metadata["resolve"]["nodes"]}
summary = []
for package in sorted(metadata["packages"], key=lambda p: (p["name"], p["version"])):
    if package["id"] not in resolved or not package["source"]:
        continue
    root = Path(package["manifest_path"]).parent
    destination = output / f'{package["name"]}-{package["version"]}'
    destination.mkdir()
    license_paths = {
        file for file in root.iterdir()
        if file.is_file() and file.name.lower().startswith(
            ("license", "licence", "copying", "copyright", "notice", "unlicense")
        )
    }
    if package.get("license_file"):
        license_paths.add(root / package["license_file"])
    for file in sorted(license_paths):
        if not file.resolve().is_relative_to(root.resolve()):
            raise ValueError(f"License outside package: {package['name']}")
        shutil.copyfile(file, destination / file.name)
    license_id = package.get("license") or "See included license file"
    # No local paths, authors, or other Cargo metadata in the output.
    summary.append(f"{package['name']} {package['version']} — {license_id}")
(output / "INDEX.txt").write_text("\n".join(summary) + "\n")
