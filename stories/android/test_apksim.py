"""Exercise apksim discovery and teardown without a real launcher."""
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import apksim


class ApksimTest(unittest.TestCase):
    def test_only_accept_one_endpoint_from_the_owner_of_this_control_socket(self):
        root = Path('/example/run/whit-a')
        app = 'p31\nn/example/run/whit-a/control.sock\nn/tmp/ds-abs-31-abcd.sock\n'
        other = 'p42\nn/example/run/whit-b/control.sock\nn/tmp/ds-abs-42-aabb.sock\n'
        self.assertEqual(apksim.mac_socket(other + app, root), '/tmp/ds-abs-31-abcd.sock')
        for table in (other, app + 'n/tmp/ds-abs-31-abce.sock\n',
                      app.replace('abs-31', 'abs-32'), app.replace('/tmp/', '/other/')):
            with self.subTest(table=table), self.assertRaises(RuntimeError):
                apksim.mac_socket(table, root)

    def test_bad_geometry_cannot_publish_a_socket(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            bounds = root/'data/data/dev.whit.stories/files/bounds'
            bounds.parent.mkdir(parents=True)
            for data in ('0 0 1080 1920 whit_' + 'a'*36, '60 672 960 576 ../outside'):
                bounds.write_text(data)
                with self.assertRaisesRegex(RuntimeError, 'bounds'):
                    apksim.endpoint(None, root)

    def test_early_exit_cleans_only_our_instance(self):
        with tempfile.TemporaryDirectory() as tmp, patch.object(Path, 'home', return_value=Path(tmp)), \
                patch.object(apksim.signal, 'signal'), patch.object(apksim.sp, 'Popen') as popen, \
                patch.object(apksim.emulator, 'stop_group', return_value=True) as stop:
            app = popen.return_value
            app.poll.return_value = 2
            pool = Path(tmp)/'.apksim/run'
            (pool/'another').mkdir(parents=True)
            out = Path(tmp)/'log'
            with self.assertRaisesRegex(RuntimeError, 'apksim exited'):
                apksim.main(out)
            stop.assert_called_with(app)
            self.assertEqual(list(pool.iterdir()), [pool/'another'])
            self.assertTrue(json.loads((out/'cleanup.json').read_text())['ok'])


if __name__ == '__main__':
    unittest.main()
