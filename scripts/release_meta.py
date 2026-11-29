"""Wersja i platforma wydania launchera — wersja z Cargo.toml (jedno źródło prawdy z src/version.rs)."""
from pathlib import Path
import platform
import re
import sys

ROOT = Path(__file__).resolve().parent.parent


def _cargo_version():
    match = re.search(r'^version\s*=\s*"([^"]+)"', (ROOT / 'Cargo.toml').read_text(encoding='utf-8'), re.M)
    if not match:
        raise RuntimeError('Brak wersji w Cargo.toml')
    return match.group(1)


VERSION = _cargo_version()


def version_tuple(value):
    match = re.fullmatch(r'v?(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)', value)
    if not match:
        raise ValueError('Nieprawidłowa wersja launchera.')
    return tuple(map(int, match.groups()))


def platform_key():
    machine = platform.machine().lower()
    arch = {'amd64': 'x64', 'x86_64': 'x64', 'arm64': 'arm64', 'aarch64': 'arm64'}.get(machine)
    system = {'win32': 'windows', 'darwin': 'macos', 'linux': 'linux'}.get(sys.platform)
    if not system or not arch or (system != 'macos' and arch != 'x64'):
        raise ValueError('Brak wydania dla tego systemu lub procesora.')
    return f'{system}-{arch}'
