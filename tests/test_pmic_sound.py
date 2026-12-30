"""The PMIC write guard opens the fields for recording and nothing else."""
from pathlib import Path
import subprocess
import tempfile
import unittest
from test_audio import function

ROOT = Path(__file__).resolve().parents[1]

# Register: bits opened for recording (vendor TurnOnADcPowerACC, Topck_Enable, SetMicPGAGain).
OPENED = {
    0x108: 0x0100,   # TOP_CKPDN1: RG_AUD_26M_PDN
    0x700: 0x7fff,   # AUDTOP_CON0: left input, gain, PGA, ADC, references
    0x702: 0x07f0,   # AUDTOP_CON1: right input, gain
    0x704: 0x00ff,   # AUDTOP_CON2: right PGA, ADC, references
    0x706: 0x0300,   # AUDTOP_CON3: RG_AUD_RSV bits 0 and 1
    0x710: 0x0008,   # AUDTOP_CON8: RG_AUDPWDBMICBIAS
    0x4000: 0x0002,  # ABB_AFE_CON0
    0x4002: 0x0010,  # ABB_AFE_CON1
    0x4016: 0x0100,  # ABB_AFE_CON11
    0x4028: 0xffff,  # ABB_AFE_PMIC_NEWIF_CFG2
}
# Every field the guard admitted before that.
BEFORE = {
    0x000: 0x0018, 0x002: 0x00f0, 0x004: 0x000a, 0x006: 0x001f, 0x008: 0x000f, 0x00c: 0x000f, 0x01a: 0x011f,
    0x01e: 0x0003, 0x024: 0x000f, 0x026: 0x01ff, 0x028: 0x0077, 0x02a: 0x0077, 0x02c: 0x003f, 0x02e: 0x00c4,
    0x03c: 0x0020, 0x102: 0x8841, 0x108: 0x1440, 0x10e: 0x0020, 0x11a: 0x0040, 0x120: 0x0030, 0x148: 0x000a,
    0x160: 0xffff, 0x166: 0xffff, 0x16c: 0x0010, 0x172: 0xffff, 0x174: 0xffff, 0x212: 0x0030, 0x216: 0x0002,
    0x21c: 0x80ff, 0x220: 0x007f, 0x222: 0x007f, 0x230: 0x0103, 0x238: 0x0030, 0x23c: 0x0002, 0x242: 0xff7f,
    0x256: 0x0133, 0x330: 0x1f00, 0x338: 0x1f00, 0x340: 0x1f00, 0x348: 0x1f00, 0x356: 0x000f, 0x402: 0x0801,
    0x404: 0x0001, 0x416: 0x00ac, 0x418: 0x5000, 0x41c: 0x5000, 0x500: 0x0001, 0x502: 0x0001, 0x504: 0x1001,
    0x506: 0x4001, 0x508: 0x0001, 0x50c: 0x8000, 0x512: 0x4002, 0x52a: 0x0010, 0x52c: 0x0080, 0x532: 0x00e0,
    0x542: 0x8004, 0x544: 0x00e0, 0x552: 0x0001, 0x556: 0x0001, 0x70c: 0x0010, 0x758: 0x0010, 0x76e: 0x00e8,
    0x776: 0x8000, 0x778: 0x8000, 0x8000: 0xffff, 0x8004: 0x000d, 0x8008: 0x0010, 0x800a: 0x003f, 0x800c: 0x003f,
    0x800e: 0x001f, 0x8010: 0x001f, 0x8012: 0x0007, 0x8014: 0x000f, 0x8016: 0x007f, 0x8018: 0x003f, 0x801a: 0x003f,
    0x801c: 0x001f, 0x801e: 0x001f, 0x8020: 0x0007, 0x8022: 0x000f, 0x8024: 0x007f, 0x803c: 0x0001,
}
# Mainline include/linux/mfd/mt6323/registers.h, first and last register.
PROTECTED = {
    'charger and its watchdog (CHR_CON)': (0x000, 0x03a), 'start-up and thermal (STRUP)': (0x03c, 0x050),
    'speaker driver (SPK)': (0x052, 0x06a), 'resets (TOP_RST)': (0x114, 0x11e), 'clock setup (TOP_CKCON)': (0x120, 0x12a),
    'interrupts (INT)': (0x160, 0x174), 'over-current (OC)': (0x176, 0x180), 'bus (DEW)': (0x188, 0x1a6),
    'buck control (BUCK)': (0x200, 0x20a), 'processor buck (VPROC)': (0x20c, 0x230), 'system buck (VSYS)': (0x232, 0x256),
    'radio buck (VPA, BUCK_K)': (0x300, 0x32e), 'current sinks (ISINK)': (0x330, 0x356),
    'analog LDOs (ANALDO)': (0x400, 0x420), 'digital LDOs (DIGLDO)': (0x500, 0x560), 'fuses (EFUSE)': (0x600, 0x642),
    'battery and temperature measuring (AUXADC)': (0x714, 0x778), 'clock chip (RTC)': (0x8000, 0x803e),
}

FIXTURE = r'''
#include <assert.h>
#include <stdbool.h>
#include <stdio.h>
#include "policy.h"
#include "pwrap.h"
#define EINVAL 22
#define EPERM 1
#define BIT(n) (1U<<(n))
struct device;
struct y2_wrap {void *base;};
static unsigned mem[64],word,address,reading,writes;
static unsigned readl(void *p) {
 assert((char*)p-(char*)mem==0xa0);
 return reading?0x00360000|word:0x00300000;
}
static void writel(unsigned value,void *p) {
 unsigned off=(char*)p-(char*)mem;
 if(off==0xa4){reading=0;return;}
 assert(off==0x9c);
 if(value&BIT(31)){++writes;address=((value>>16)&0x7fff)<<1;word=value&65535;}
 else reading=1;
}
static unsigned rd(void *p,unsigned off){return readl((char*)p+off);}
static void wr(void *p,unsigned off,unsigned v){writel(v,(char*)p+off);}
static void wait(void *p){(void)p;}
static struct y2_pwrap_io wrap_io(struct y2_wrap *w){return (struct y2_pwrap_io){w->base,rd,wr,wait};}
'''


class PmicSound(unittest.TestCase):
    def run_c(self, main):
        source = (ROOT/'kernel/platform/pwrap.c').read_text()
        names = ('wrap_reg_read', 'wrap_reg_write', 'wrap_sound', 'wrap_readable', 'wrap_precious')
        with tempfile.TemporaryDirectory() as tmp:
            program = Path(tmp)/'test'
            program.with_suffix('.c').write_text(FIXTURE+''.join(function(source, name) for name in names)+main)
            subprocess.run(['clang', '-O2', '-Wall', '-Wextra', '-Werror', '-Wno-unused-parameter', '-Wno-unused-function',
                            f'-I{ROOT}/kernel/platform', f'-I{ROOT}/kernel/diagnostic',
                            str(program.with_suffix('.c')), '-o', str(program)], check=True)
            return subprocess.run([str(program)], check=True, capture_output=True, text=True).stdout

    def test_every_other_field_is_as_before(self):
        out = self.run_c('int main(void){for(unsigned r=0;r<65536;++r)if(y2_pmic_write_mask(r))'
                         'printf("%u %u\\n",r,y2_pmic_write_mask(r));}')
        now = {int(register): int(mask) for register, mask in (line.split() for line in out.splitlines())}
        self.assertEqual(now, {register: BEFORE.get(register, 0) | OPENED.get(register, 0)
                               for register in BEFORE.keys() | OPENED.keys()})
        for register, mask in OPENED.items():
            self.assertFalse(BEFORE.get(register, 0) & mask, hex(register))

    def test_nothing_opened_belongs_to_power(self):
        for name, (first, last) in PROTECTED.items():
            with self.subTest(name):
                self.assertFalse([hex(register) for register in OPENED if first <= register <= last])

    def test_the_transport_takes_the_opened_bits_only(self):
        rows = ','.join(f'{{{register},{mask}}}' for register, mask in OPENED.items())
        self.run_c('static const unsigned opened[][2]={'+rows+r'''};
int main(void) {
 struct y2_wrap w={mem};
 for(unsigned i=0;i<sizeof(opened)/sizeof(*opened);++i)for(unsigned was=0;was<65536;was+=0x5555)
  for(unsigned bit=0;bit<16;++bit) {
   unsigned reg=opened[i][0],before=writes;
   word=was;
   int ret=wrap_reg_write(&w,reg,was^BIT(bit));
   if(y2_pmic_write_mask(reg)&BIT(bit))assert(!ret&&writes==before+1&&address==reg&&word==(was^BIT(bit)));
   else assert(ret==-EPERM&&writes==before&&word==was);
  }
}''')

    def test_the_sound_block_can_be_read_and_is_not_dumped(self):
        self.run_c(r'''
int main(void) {
 for(unsigned reg=0;reg<65536;++reg) {
  bool sound=reg>=0x4000&&reg<=0x402e;
  assert(wrap_readable(0,reg)==(!(reg&1)&&(reg<0x1000||sound||(reg>=0x8000&&reg<=0x803e))));
  assert(wrap_precious(0,reg)==(sound||reg==0x8002));
 }
}''')


if __name__ == '__main__':
    unittest.main()
