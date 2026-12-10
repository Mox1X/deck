"""Contract checks for fragmented terminal output used by the PTY scenarios."""
import codecs
import unittest
from terminal_screen import Screen


class ScreenTests(unittest.TestCase):
    def test_fragmented_utf8_and_cursor_sequences_keep_cell_positions(self):
        screen = Screen(16, 4)
        decoder = codecs.getincrementaldecoder('utf-8')()
        data = '\x1b[2J\x1b[2;3H音楽e\u0301\x1b[0m\x1b[2;12H123'.encode()
        for byte in data:
            screen.feed(decoder.decode(bytes([byte])))
        self.assertEqual(screen.grid[1][2], '音')
        self.assertEqual(screen.grid[1][4], '楽')
        self.assertEqual(screen.grid[1][6], 'e\u0301')
        self.assertEqual(''.join(screen.grid[1][11:14]), '123')
        screen.feed('\x1b[2;12H\x1b[K')
        self.assertEqual(screen.grid[1][11:], [' '] * 5)

    def test_clear_and_resize_replacement_do_not_retain_old_overlay_text(self):
        screen = Screen(20, 4)
        screen.feed('Invalid filter\x1b[1;1H\x1b[2KReady')
        self.assertNotIn('Invalid filter', screen.text())
        self.assertTrue(screen.text().startswith('Ready'))
        screen.feed('\x1b[2J')
        self.assertFalse(screen.text().strip())


if __name__ == '__main__':
    unittest.main()
