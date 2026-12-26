"""The five front buttons raise interrupts instead of being asked every 20 ms."""
from pathlib import Path
import re
import unittest

ROOT = Path(__file__).resolve().parents[1]
BUTTONS = {6: 'KEY_LEFT', 7: 'KEY_BACK', 9: 'KEY_RIGHT', 10: 'KEY_PLAYPAUSE', 54: 'KEY_ENTER'}


class FrontButtons(unittest.TestCase):
    def setUp(self):
        dts = (ROOT / 'kernel/dts/innioasis-y2.dts').read_text()
        body = dts[dts.index('navigation-keys {'):]
        self.node = body[:body.index('\n    };')]
        self.pins = (ROOT / 'kernel/platform/pinctrl.c').read_text()

    def test_nothing_polls_them(self):
        self.assertIn('compatible = "gpio-keys";', self.node)
        self.assertNotIn('poll-interval', self.node)
        # Both builds share this device tree.
        for name in ('production', 'first-boot'):
            config = (ROOT / f'kernel/config/{name}.config').read_text()
            self.assertRegex(config, '(?m)^CONFIG_KEYBOARD_GPIO=y$')
            self.assertNotIn('KEYBOARD_GPIO_POLLED', config)

    def test_keys_pins_and_stock_debounce(self):
        keys = re.findall(r'<&pio (\d+) GPIO_ACTIVE_LOW>; linux,code = <(\w+)>; debounce-interval = <(\d+)>;', self.node)
        self.assertEqual({int(pin): key for pin, key, _ in keys}, BUTTONS)
        self.assertEqual({int(pin): int(ms) for pin, _, ms in keys}, {6: 32, 7: 32, 9: 32, 10: 32, 54: 16})

    def test_the_pin_driver_lets_each_raise_an_interrupt(self):
        body = self.pins[self.pins.index('static bool eint_pin('):]
        allowed = {int(n) for n in re.findall(r'n == (\d+)', body[:body.index('\n}')])}
        self.assertEqual(allowed, {25, 55, *BUTTONS})
        self.assertEqual(self.pins.count('if (!eint_pin(n))'), 2)

    def test_only_power_ends_a_suspend(self):
        self.assertNotRegex(self.node, r'(?m)^\s*(wakeup-source|gpio-key,wakeup)|; wakeup-source;')


if __name__ == '__main__':
    unittest.main()
