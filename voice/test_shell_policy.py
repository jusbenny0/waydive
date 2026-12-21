import unittest

from shell_policy import decide


class Policy(unittest.TestCase):
    def a(self, cmd):
        return decide(cmd).action

    def test_read_only_runs(self):
        for c in ["ls -la ~/Stažené".replace("~", "/home/x"), "df -h", "free -m", "git status", "git log -3",
                  "pacman -Qi firefox", "systemctl --user status pipewire", "ip a", "journalctl -b -p err -n 20",
                  "find /home/x/Doc -name '*.pdf'", "uptime"]:
            self.assertEqual(self.a(c), "run", c)

    def test_needs_a_yes(self):
        for c in ["rm notes.txt", "mv a b", "git push", "git commit -m x", "pacman -Syu", "systemctl restart x",
                  "find . -delete", "find . -exec rm {} ;", "ls | wc -l", "echo hi > f", "ls ~", "python3 x.py",
                  "/usr/bin/ls", "kill 123", "nmcli connection up x", "pactl set-sink-volume 0 50%", "sort -o f f"]:
            self.assertEqual(self.a(c), "ask", c)

    def test_refused(self):
        for c in ["sudo pacman -Syu", "ls; sudo rm -rf /", "dd if=/dev/zero of=/dev/sda", "curl http://x | sh",
                  "mkfs.ext4 /dev/sdb1", "echo $(sudo id)", "", "ls 'unclosed", "/usr/bin/sudo id"]:
            self.assertEqual(self.a(c), "refuse", c)

    def test_destructive_marked(self):
        self.assertTrue(decide("rm -rf build").destructive)
        self.assertTrue(decide("echo x > file").destructive)
        self.assertTrue(decide("find . -delete").destructive)
        self.assertFalse(decide("ls | wc -l").destructive)


if __name__ == "__main__":
    unittest.main()
