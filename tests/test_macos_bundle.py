from pathlib import Path
import plistlib
import tempfile
import unittest
from unittest.mock import patch
from scripts.build_release import configure_macos_bundle, install_macos_icon
from scripts.release_meta import VERSION


class MacBundleTests(unittest.TestCase):
    def test_microphone_metadata_is_added_before_resigning(self):
        with tempfile.TemporaryDirectory() as directory:
            app = Path(directory) / 'Test.app'
            (app / 'Contents').mkdir(parents=True)
            path = app / 'Contents/Info.plist'
            path.write_bytes(plistlib.dumps({'CFBundleIdentifier':'pl.zakoland.launcher', 'NSHighResolutionCapable':True}))
            def check_command(command, **kwargs):
                self.assertTrue(plistlib.loads(path.read_bytes())['NSMicrophoneUsageDescription'])
            with patch('scripts.build_release.subprocess.run', side_effect=check_command) as run:
                configure_macos_bundle(app)
                self.assertEqual(run.call_count, 2)
                signing = run.call_args_list[0].args[0]
                entitlements = plistlib.loads(Path(signing[signing.index('--entitlements')+1]).read_bytes())
                self.assertEqual(entitlements, {'com.apple.security.device.audio-input':True})
            info = plistlib.loads(path.read_bytes())
            self.assertEqual(info['CFBundleIdentifier'],'pl.zakoland.launcher')
            self.assertEqual(info['CFBundleShortVersionString'], VERSION)
            self.assertEqual(info['CFBundleIconFile'], 'ZakolandLauncher')

    def test_icon_is_copied_into_the_bundle(self):
        with tempfile.TemporaryDirectory() as directory:
            app = Path(directory) / 'Test.app'
            install_macos_icon(app)
            icon = app / 'Contents/Resources/ZakolandLauncher.icns'
            self.assertEqual(icon.read_bytes()[:4], b'icns')
