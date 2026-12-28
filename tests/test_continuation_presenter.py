import unittest
from unittest.mock import patch

from nx.continuation.presenter import build_groups


class PresenterTests(unittest.TestCase):
    @patch('nx.continuation.presenter.task_metadata', return_value={})
    def test_unresolved_failure_is_counted_separately(self, _metadata):
        row = dict(state='failed', revision='a', operation_id='op', thread_id='t',
                   note='', updated_at=1, unresolved=True)
        confirmed = dict(row, revision='b', thread_id='u', unresolved=False)
        group, = build_groups(None, [row, confirmed], [], details=True)
        self.assertEqual((group['phase'], group['unresolved'], group['failed']),
                         ('unresolved', 1, 1))
        self.assertEqual([(i['state'], i['can_ack']) for i in group['items']],
                         [('unresolved', True), ('failed', False)])
        self.assertEqual(build_groups(None, [confirmed], [])[0]['phase'], 'failed')
        self.assertEqual(row['state'], 'failed')
