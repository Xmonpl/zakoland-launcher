"""Buduje launcher i updater w Rust (cargo) i pakuje przenośne archiwum wydania na GitHub."""
import hashlib
import os
from pathlib import Path
import plistlib
import shutil
import subprocess
import sys
import tarfile

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT))
from scripts.release_meta import VERSION, platform_key



MAC_ICON = 'ZakolandLauncher'


def install_macos_icon(app):
    """Puts the app icon in the bundle; Info.plist names it in CFBundleIconFile."""
    resources = app / 'Contents/Resources'
    resources.mkdir(parents=True, exist_ok=True)
    shutil.copy2(ROOT / 'assets/icons/zakoland.icns', resources / f'{MAC_ICON}.icns')


def configure_macos_bundle(app):
    plist = app / 'Contents/Info.plist'
    with plist.open('rb') as source:
        info = plistlib.load(source)
    info['NSMicrophoneUsageDescription'] = 'Minecraft używa mikrofonu do rozmów z innymi graczami przez Simple Voice Chat.'
    info['CFBundleShortVersionString'] = VERSION
    info['CFBundleVersion'] = VERSION
    info['CFBundleIconFile'] = MAC_ICON
    with plist.open('wb') as output:
        plistlib.dump(info, output)
    # Changing Info.plist invalidates the outer bundle signature. Nested binaries
    # retain their signatures; sign the updated app before archiving/DMG.
    subprocess.run(['codesign', '--force', '--sign', '-', '--entitlements',
                    str(ROOT / 'installers/macos.entitlements'), str(app)], check=True)
    subprocess.run(['codesign', '--verify', '--deep', '--strict', str(app)], check=True)


def build_rust_bundle():
    subprocess.run(['cargo', 'build', '--release', '--bins'], cwd=ROOT, check=True)
    target_dir = ROOT / 'target' / 'release'
    dist = ROOT / 'dist'
    if dist.exists():
        shutil.rmtree(dist)
    dist.mkdir(parents=True, exist_ok=True)

    if sys.platform == 'darwin':
        app = dist / 'ZakolandLauncher.app'
        macos_dir = app / 'Contents/MacOS'
        fw_dir = app / 'Contents/Frameworks'
        res_dir = app / 'Contents/Resources/zakoland_launcher'
        macos_dir.mkdir(parents=True, exist_ok=True)
        fw_dir.mkdir(parents=True, exist_ok=True)
        res_dir.mkdir(parents=True, exist_ok=True)

        launcher_bin = macos_dir / 'ZakolandLauncher'
        updater_bin = macos_dir / 'ZakolandUpdater'
        updater_fw = fw_dir / 'ZakolandUpdater'
        shutil.copy2(target_dir / 'ZakolandLauncher', launcher_bin)
        shutil.copy2(target_dir / 'ZakolandUpdater', updater_bin)
        shutil.copy2(target_dir / 'ZakolandUpdater', updater_fw)
        launcher_bin.chmod(0o755)
        updater_bin.chmod(0o755)
        updater_fw.chmod(0o755)
        shutil.copy2(ROOT / 'zakoland_launcher/distribution.json', res_dir / 'distribution.json')
        install_macos_icon(app)

        info = {
            'CFBundleName': 'ZakolandLauncher',
            'CFBundleDisplayName': 'Zakoland Launcher',
            'CFBundleIdentifier': 'pl.zakoland.launcher',
            'CFBundleExecutable': 'ZakolandLauncher',
            'CFBundlePackageType': 'APPL',
            'CFBundleIconFile': MAC_ICON,
            'CFBundleShortVersionString': VERSION,
            'CFBundleVersion': VERSION,
            'NSHighResolutionCapable': True,
            'NSMicrophoneUsageDescription': 'Minecraft używa mikrofonu do rozmów z innymi graczami przez Simple Voice Chat.',
        }
        with (app / 'Contents/Info.plist').open('wb') as out:
            plistlib.dump(info, out)

        # Sign nested binaries before signing the outer .app bundle
        subprocess.run(['codesign', '--force', '--sign', '-', str(updater_fw)], check=True)
        subprocess.run(['codesign', '--force', '--sign', '-', str(updater_bin)], check=True)
        configure_macos_bundle(app)
        return 'ZakolandLauncher.app'

    app_dir = dist / 'ZakolandLauncher'
    internal_dir = app_dir / '_internal'
    cfg_dir = app_dir / 'zakoland_launcher'
    internal_dir.mkdir(parents=True, exist_ok=True)
    cfg_dir.mkdir(parents=True, exist_ok=True)
    ext = '.exe' if sys.platform == 'win32' else ''
    launcher_name = f'ZakolandLauncher{ext}'
    updater_name = f'ZakolandUpdater{ext}'
    shutil.copy2(target_dir / launcher_name, app_dir / launcher_name)
    shutil.copy2(target_dir / updater_name, app_dir / updater_name)
    shutil.copy2(target_dir / updater_name, internal_dir / updater_name)
    if sys.platform != 'win32':
        (app_dir / launcher_name).chmod(0o755)
        (app_dir / updater_name).chmod(0o755)
        (internal_dir / updater_name).chmod(0o755)
    shutil.copy2(ROOT / 'zakoland_launcher/distribution.json', cfg_dir / 'distribution.json')
    if sys.platform.startswith('linux'):
        # the installer's .desktop entry points at it (Windows has the icon inside the .exe)
        shutil.copy2(ROOT / 'assets/icons/zakoland.png', app_dir / 'zakoland.png')
    return 'ZakolandLauncher'


def main():
    name = build_rust_bundle()

    output = ROOT / 'release'
    output.mkdir(exist_ok=True)
    archive = output / f'ZakolandLauncher-{VERSION}-{platform_key()}.tar.gz'
    with tarfile.open(archive, 'w:gz') as bundle:
        bundle.add(ROOT / 'dist' / name, arcname=name)
    with archive.open('rb') as source:
        digest = hashlib.file_digest(source, 'sha256').hexdigest()
    archive.with_name(archive.name + '.sha256').write_text(f'{digest}  {archive.name}\n', encoding='utf-8')
    print(archive)


if __name__ == '__main__':
    main()
