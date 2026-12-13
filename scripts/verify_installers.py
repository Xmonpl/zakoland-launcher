"""Exercise the installer on an isolated path on its native CI runner."""
import os
from pathlib import Path
import plistlib
import subprocess
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT))
from scripts.release_meta import VERSION, platform_key


def main():
    stem = ROOT / 'release' / f'ZakolandLauncher-{VERSION}-{platform_key()}'
    with tempfile.TemporaryDirectory(prefix='zakoland installer test ') as temp:
        root = Path(temp)
        if sys.platform == 'win32':
            target = root / 'Installed Launcher'
            subprocess.run([str(stem) + '-setup.exe', '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', '/SP-',
                            f'/DIR={target}', f'/LOG={root / "setup.log"}'], check=True, timeout=120)
            assert (target / 'app/ZakolandLauncher.exe').is_file()
            assert (target / 'app/_internal/ZakolandUpdater.exe').is_file()
            assert (target / 'unins000.exe').is_file()
            # Files added later by the self-updater must also be removed on uninstall.
            (target / 'app/updated-file.txt').write_text('test')
            subprocess.run([str(target / 'unins000.exe'), '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART'], check=True, timeout=60)
            for _ in range(50):
                if not (target / 'app').exists():
                    break
                time.sleep(0.1)
            assert not (target / 'app').exists()
        elif sys.platform == 'darwin':
            result = subprocess.run(['hdiutil', 'attach', '-readonly', '-nobrowse', '-plist', str(stem) + '.dmg'], check=True, capture_output=True)
            entities = plistlib.loads(result.stdout)['system-entities']
            mounted = next(Path(e['mount-point']) for e in entities if 'mount-point' in e)
            try:
                app = mounted / 'ZakolandLauncher.app'
                assert (app / 'Contents/MacOS/ZakolandLauncher').is_file()
                assert (mounted / 'Applications').is_symlink()
                with (app / 'Contents/Info.plist').open('rb') as source:
                    info = plistlib.load(source)
                assert info.get('NSMicrophoneUsageDescription')
                assert info['CFBundleShortVersionString'] == VERSION
                assert (app / 'Contents/Resources' / (info['CFBundleIconFile'] + '.icns')).is_file()
                signature = subprocess.run(['codesign', '-d', '--entitlements', ':-', str(app)], check=True, capture_output=True)
                assert plistlib.loads(signature.stdout).get('com.apple.security.device.audio-input') is True
                subprocess.run(['codesign', '--verify', '--deep', '--strict', str(app)], check=True)
            finally:
                subprocess.run(['hdiutil', 'detach', str(mounted)], check=True)
        else:
            env = {**os.environ, 'XDG_DATA_HOME': str(root / 'data'), 'ZAKOLAND_BIN_DIR': str(root / 'bin')}
            installer = str(stem) + '-setup.run'
            subprocess.run(['sh', installer], env=env, check=True, timeout=120)
            target = root / 'data/zakoland-launcher'
            assert (target / 'app/ZakolandLauncher').is_file()
            assert (root / 'bin/zakoland-launcher').is_symlink()
            desktop = (root / 'data/applications/pl.zakoland.launcher.desktop').read_text()
            assert f'Exec="{target}/app/ZakolandLauncher"' in desktop
            assert f'Icon={target}/app/zakoland.png' in desktop and (target / 'app/zakoland.png').is_file()
            # Reinstall exercises the upgrade path and preserves unrelated game data.
            saved = root / 'data/ZakolandLauncher/game'
            saved.mkdir(parents=True)
            (saved / 'options.txt').write_text('keep')
            subprocess.run(['sh', installer], env=env, check=True, timeout=120)
            subprocess.run(['sh', str(target / 'uninstall.sh')], env=env, check=True, timeout=30)
            assert not (target / 'app').exists()
            assert not (root / 'bin/zakoland-launcher').is_symlink()
            assert (saved / 'options.txt').read_text() == 'keep'
    print('Installer verified: ' + platform_key())


if __name__ == '__main__':
    main()
