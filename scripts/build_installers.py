"""Native per-user installers, retaining a writable application for self-updates."""
import hashlib
import os
from pathlib import Path
import shutil
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT))
from scripts.release_meta import VERSION, platform_key


def checksum(path):
    with path.open('rb') as source:
        digest = hashlib.file_digest(source, 'sha256').hexdigest()
    path.with_name(path.name + '.sha256').write_text(f'{digest}  {path.name}\n', encoding='utf-8')


def windows(output, stem):
    compiler = shutil.which('ISCC.exe') or str(Path(os.environ.get('ProgramFiles(x86)', r'C:\Program Files (x86)')) / 'Inno Setup 6' / 'ISCC.exe')
    subprocess.run([compiler, '/Qp', f'/DAppVersion={VERSION}', f'/DSourceDir={ROOT / "dist/ZakolandLauncher"}',
                    f'/DOutputDir={output}', str(ROOT / 'installers/windows.iss')], check=True)
    return output / f'{stem}-setup.exe'


def macos(output, stem):
    stage = ROOT / 'build' / f'dmg-{platform_key()}'
    if stage.exists():
        shutil.rmtree(stage)
    stage.mkdir(parents=True)
    # ditto preserves bundle symlinks and code signatures.
    subprocess.run(['ditto', str(ROOT / 'dist/ZakolandLauncher.app'), str(stage / 'ZakolandLauncher.app')], check=True)
    (stage / 'Applications').symlink_to('/Applications')
    (stage / 'Instalacja.txt').write_text(
        'Przeciągnij ZakolandLauncher.app do Applications (Aplikacje).\n'
        'Następnie wysuń obraz dysku i uruchom launcher z Aplikacji.\n'
        'Java zostanie pobrana automatycznie przy przygotowaniu gry.\n'
        'Jeżeli nie możesz zapisywać w /Applications, skopiuj aplikację do ~/Applications.\n', encoding='utf-8')
    target = output / f'{stem}.dmg'
    subprocess.run(['hdiutil', 'create', '-ov', '-format', 'UDZO', '-fs', 'HFS+',
                    '-volname', 'Zakoland Launcher', '-srcfolder', str(stage), str(target)], check=True)
    subprocess.run(['hdiutil', 'verify', str(target)], check=True)
    return target


def linux(output, stem):
    archive = output / f'{stem}.tar.gz'
    with archive.open('rb') as source:
        digest = hashlib.file_digest(source, 'sha256').hexdigest()
    header = (ROOT / 'installers/linux.sh').read_text()
    # Count after replacement: markers never insert or remove newline characters.
    count = header.count('\n')
    header = header.replace('@PAYLOAD_LINE@', str(count + 1)).replace('@HEADER_LINES@', str(count)).replace('@SHA256@', digest)
    target = output / f'{stem}-setup.run'
    with target.open('wb') as dest, archive.open('rb') as source:
        dest.write(header.encode('utf-8'))
        shutil.copyfileobj(source, dest)
    target.chmod(0o755)
    return target


def main():
    output = ROOT / 'release'
    output.mkdir(exist_ok=True)
    stem = f'ZakolandLauncher-{VERSION}-{platform_key()}'
    builder = {'win32': windows, 'darwin': macos, 'linux': linux}[sys.platform]
    target = builder(output, stem)
    checksum(target)
    print(target)


if __name__ == '__main__':
    main()
