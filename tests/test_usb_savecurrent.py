"""POWER-FINAL-13 USB PHY save-current across system sleep. Synthetic evidence only.

The expected write transcript is the Y2 FM kernel's usb_phy_savecurrent_internal
(0xc04d98f0), decoded from the retained stock image."""
from pathlib import Path
import unittest
from test_power import run_c
from test_cpu_idle_completion import function

ROOT = Path(__file__).resolve().parents[1]
FAKE = r'''
#include <assert.h>
#include <stdio.h>
#include <string.h>
#include "../usb/savecurrent.h"
static unsigned char phy[0x100];
static char log_[128][24];static unsigned logs;
static void note(const char *s){assert(logs<128);snprintf(log_[logs++],24,"%s",s);}
static unsigned rd(void *c,unsigned o){(void)c;return phy[o];}
static void wr(void *c,unsigned o,unsigned v){char s[24];(void)c;assert(v<256);phy[o]=v;snprintf(s,24,"%02x=%02x",o,v);note(s);}
static void dl(void *c,unsigned us){char s[24];(void)c;snprintf(s,24,"udelay%u",us);note(s);}
static const struct y2_phy_io io={0,rd,wr,dl};
'''


class SaveCurrent(unittest.TestCase):
    def test_sequence_matches_stock_usb_phy_savecurrent_internal(self):
        # Start from the recovered state Y2 proves at boot (recover.h clears these).
        run_c(FAKE + r'''
int main(void) {
 unsigned char saved[Y2_PHY_SAVE_REGS];
 phy[0x1a]=0x10; phy[0x63]=0x00; phy[0x68]=0x00; phy[0x69]=0x00; phy[0x6a]=0x00;
 phy[0x6b]=0x00; phy[0x6c]=0x00; phy[0x6d]=0x00; phy[0x6e]=0x00;
 y2_phy_save(&io,saved);
 y2_phy_savecurrent(&io);
 static const char *stock[]={"6b=00","6e=00","6a=00","68=c0","68=c0","68=d0","68=d4","69=00",
  "6a=ba","1a=10","1a=00","udelay800","63=02","udelay1","6a=be","udelay1","6c=00","6c=2e","6d=3e"};
 assert(logs==sizeof(stock)/sizeof(stock[0]));
 for(unsigned i=0;i<logs;i++){ if(strcmp(log_[i],stock[i])){printf("%u %s != %s\n",i,log_[i],stock[i]);return 1;} }
 /* Final state: PHY suspended (force_suspendm), BC1.1 and VBUS comparator off. */
 assert(phy[0x6a]==0xbe && phy[0x68]==0xd4 && phy[0x1a]==0x00 && phy[0x63]==0x02);
 return 0;
}
''')

    def test_restore_is_exact_and_releases_suspendm_before_other_forces(self):
        run_c(FAKE + r'''
int main(void) {
 static const unsigned char before[9]={0x10,0x00,0x00,0x00,0x00,0x00,0x00,0x00,0x00};
 unsigned char saved[Y2_PHY_SAVE_REGS];
 for(unsigned i=0;i<9;i++) phy[y2_phy_save_offsets[i]]=before[i];
 y2_phy_save(&io,saved);
 y2_phy_savecurrent(&io);
 logs=0;
 assert(y2_phy_restore(&io,saved)==0);
 for(unsigned i=0;i<9;i++) assert(phy[y2_phy_save_offsets[i]]==before[i]);
 /* udelay50, 0x6b, 0x6e, then 0x6a with only force_suspendm released (0xbe->0xba). */
 assert(!strcmp(log_[0],"udelay50") && !strcmp(log_[1],"6b=00") && !strcmp(log_[2],"6e=00"));
 assert(!strcmp(log_[3],"6a=ba") && !strcmp(log_[4],"68=00") && !strcmp(log_[5],"69=00"));
 assert(!strcmp(log_[6],"6a=00") && !strcmp(log_[7],"1a=10") && !strcmp(log_[8],"63=00"));
 assert(!strcmp(log_[9],"udelay800") && !strcmp(log_[10],"6c=00") && !strcmp(log_[11],"6d=00"));
 /* A session-time forced 0x6c/0x6d value is restored as it was, not as recover.h's zeros. */
 phy[0x6c]=0x2e; phy[0x6d]=0x3e; y2_phy_save(&io,saved); y2_phy_savecurrent(&io);
 assert(y2_phy_restore(&io,saved)==0 && phy[0x6c]==0x2e && phy[0x6d]==0x3e);
 return 0;
}
''')

    def test_awake_the_phy_is_low_exactly_while_the_clock_is_off_with_no_cable(self):
        source = (ROOT / 'kernel/platform/usb.c').read_text()
        names = ('y2_usb_bus_gate', 'y2_usb_bus_restore', 'y2_usb_phy_low', 'y2_usb_phy_back')
        run_c(r'''
#include <assert.h>
#include <errno.h>
#include <stdbool.h>
#include <stdio.h>
#include <string.h>
#include "../usb/savecurrent.h"
#define READ_ONCE(x) (x)
#define BIT(x) (1U<<(x))
#define pr_err(...) (++told)
static unsigned char phy[0x100];
static unsigned char *y2_usb_phy=phy;
static unsigned refs=1,mask,told,stuck,accesses;
static int y2_usb_bus_clock,fail_gate;
static bool y2_usb_clock_enabled=true,y2_usb_finished,y2_phy_saved_valid,y2_phy_idle_enabled=true;
static unsigned y2_usb_clock_gates,y2_usb_clock_restores,y2_usb_clock_failures;
static struct {int result;unsigned polls,chrdet;} y2_live;
static struct y2_phy_idle y2_phy_idle;
/* No register may be touched without its clock. */
static unsigned rd(void *c,unsigned o){assert(refs==1);++accesses;return phy[o];}
static void wr(void *c,unsigned o,unsigned v){assert(refs==1);++accesses;if(!(stuck && o==0x68))phy[o]=v;}
static void dl(void *c,unsigned us){}
static const struct y2_phy_io y2_phy_io={0,rd,wr,dl};
static void clk_disable(int clock){assert(refs==1);--refs;if(!fail_gate)mask|=BIT(10);}
static int clk_enable(int clock){assert(!refs);++refs;mask&=~BIT(10);return 0;}
static int y2_ccf_usb_read(unsigned address,unsigned *value){*value=mask;return 0;}
static void y2_usb_phy_low(void);
static void y2_usb_phy_back(void);
''' + ''.join(function(source, n) for n in names) + r'''
#define LOW (phy[0x6a]==0xbe)
static void cycle(bool low){
 unsigned char before[0x100];memcpy(before,phy,sizeof(phy));
 assert(!y2_usb_bus_gate() && !refs && LOW==low && y2_phy_idle.low==low);
 assert(!y2_usb_bus_gate() && LOW==low);
 assert(!y2_usb_bus_restore() && refs==1 && !LOW && !y2_phy_idle.low);
 assert(!y2_usb_bus_restore() && !memcmp(before,phy,sizeof(phy)));
}
int main(void){
 phy[0x1a]=0x10;
 cycle(false);                                   /* the cable was not looked at yet */
 y2_live.polls=1;y2_live.chrdet=0x1d1;cycle(true); /* other bits of the register are no cable */
 y2_live.chrdet=0x1f1;cycle(false);              /* a charger is in */
 y2_live.chrdet=0x10000;cycle(false);            /* not readable */
 y2_live.chrdet=0;y2_phy_idle_enabled=false;cycle(false);y2_phy_idle_enabled=true;
 y2_live.result=-EIO;cycle(false);y2_live.result=0;
 y2_phy_saved_valid=true;cycle(false);y2_phy_saved_valid=false; /* system sleep owns the saved bytes */
 for(unsigned i=0;i<50;i++)cycle(true);
 assert(y2_phy_idle.saves==51 && y2_phy_idle.restores==51 && !y2_phy_idle.mismatches && !told);
 /* The clock refuses to stop: the PHY is back before anybody uses it. */
 fail_gate=1;assert(y2_usb_bus_gate()==-EIO && refs==1 && !LOW && !y2_phy_idle.low);
 fail_gate=0;y2_usb_clock_failures=0;
 /* A byte that does not come back: said once, and never low again. */
 assert(!y2_usb_bus_gate() && LOW);stuck=1;assert(!y2_usb_bus_restore() && told==1 && y2_phy_idle.broken);
 stuck=0;assert(!y2_usb_bus_gate() && y2_phy_idle.mismatches==1 && !y2_phy_idle.low);
}
''')

    def test_sleep_leaves_a_phy_alone_that_is_already_low(self):
        source = (ROOT / 'kernel/platform/usb.c').read_text()
        suspend = source[source.index('static int y2_usb_suspend_noirq('):source.index('static int y2_usb_resume_noirq(')]
        self.assertLess(suspend.index('if (y2_phy_idle.low)'), suspend.index('y2_phy_save(&y2_phy_io'))

    def test_placement_only_in_parent_noirq_without_cable_or_session(self):
        source = (ROOT / 'kernel/platform/usb.c').read_text()
        suspend = source[source.index('static int y2_usb_suspend_noirq('):source.index('static int y2_usb_resume_noirq(')]
        for guard in ('y2_phy_savecurrent_enabled', 'y2_usb_finished', 'y2_live.result',
                      'y2_usb_child && !READ_ONCE(y2_usb_detached)', 'power.chrdet & 0x20'):
            self.assertIn(guard, suspend)
        self.assertLess(suspend.index('y2_phy_save(&y2_phy_io'), suspend.index('y2_phy_savecurrent(&y2_phy_io)'))
        self.assertIn('.suspend_noirq = y2_usb_suspend_noirq, .resume_noirq = y2_usb_resume_noirq', source)
        self.assertIn('&dev_attr_phy_savecurrent.attr', source)
        self.assertEqual(source.count('y2_phy_savecurrent(&y2_phy_io)'), 1)


if __name__ == '__main__':
    unittest.main()
