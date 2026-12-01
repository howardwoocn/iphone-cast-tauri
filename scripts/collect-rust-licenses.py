"""Collect notices from the locally downloaded, locked Cargo package sources."""
import json, re, shutil, tomllib
from pathlib import Path
root=Path(__file__).resolve().parents[1]
lock=tomllib.loads((root/'src-tauri/Cargo.lock').read_text(encoding='utf-8'))
registry=Path.home()/'.cargo/registry/src'
license_root=root/'licenses/rust'
expected={f"{p['name']}-{p['version']}" for p in lock['package'] if p.get('source','').startswith('registry+')}
records=[]
for package in lock['package']:
    if not package.get('source','').startswith('registry+'):continue
    candidates=list(registry.glob(f"*/{package['name']}-{package['version']}"))
    if not candidates:continue
    source=candidates[0]
    manifest=tomllib.loads((source/'Cargo.toml').read_text(encoding='utf-8'))['package']
    destination=license_root/f"{package['name']}-{package['version']}"
    files=[p for p in source.iterdir() if p.is_file() and re.match(r'^(licen[sc]e|copying|notice)([._-]|$)',p.name,re.I)]
    destination.mkdir(parents=True,exist_ok=True)
    for file in files:shutil.copy2(file,destination/file.name)
    records.append({'name':package['name'],'version':package['version'],'license':manifest.get('license'),'repository':manifest.get('repository'),'licenseFiles':[p.name for p in files]})
# Keep notices for locked but not locally downloaded platform dependencies. Only
# prune whole package directories that are absent from the current lockfile.
removed=[]
if license_root.exists():
    resolved_root=license_root.resolve()
    if resolved_root!=root/'licenses/rust':raise RuntimeError('License directory must not redirect outside the workspace')
    for directory in license_root.iterdir():
        if not directory.is_dir() or directory.is_symlink() or directory.name in expected:continue
        target=directory.resolve()
        if target.parent!=resolved_root:raise RuntimeError(f'Unsafe license cleanup path: {target}')
        shutil.rmtree(target)
        removed.append(directory.name)
(root/'dependencies/rust-licenses.json').write_text(json.dumps(records,indent=2)+'\n',encoding='utf-8')
print(f'Collected notices for {len(records)} locked Rust package sources; removed {len(removed)} obsolete package directories.')
