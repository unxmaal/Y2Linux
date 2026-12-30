"""The microphone's registers go on in order, only where the guard allows, and all go back."""
from pathlib import Path
import subprocess
import tempfile
import unittest
from test_audio import function

ROOT = Path(__file__).resolve().parents[1]
FLAGS = ['clang', '-O2', '-Wall', '-Wextra', '-Werror', '-Wno-unknown-warning-option', '-Wno-unused-parameter',
         '-Wno-unused-function', f'-I{ROOT}/kernel/audio', f'-I{ROOT}/kernel/platform']

MAPS = r'''
#include <assert.h>
#include <stdbool.h>
#include <stddef.h>
#include <string.h>
#include "policy.h"
#include "mt6582-afe.h"
#define ENOMEM 12
#define EIO 5
#define EINVAL 22
#define ENODEV 19
#define EBUSY 16
#define BIT(n) (1U<<(n))
struct regmap {bool pmic; unsigned r[0x8000/2];};
static int op,fail,fail_to,late,atomic; /* late: a failing write arrives all the same */
static bool deaf; static unsigned deaf_reg;
static int broken(void){++op;return fail&&op>=fail&&op<=fail_to;}
static int regmap_read(struct regmap *m,unsigned r,unsigned *v) {
 assert(!(m->pmic&&atomic));
 if(broken())return -EIO;
 *v=m->r[r/2];return 0;
}
static int regmap_update_bits(struct regmap *m,unsigned r,unsigned mask,unsigned v) {
 int bad=broken();
 assert(!(m->pmic&&atomic));
 if(m->pmic)assert(!(mask&~y2_pmic_write_mask(r)));
 if((!bad||late)&&!(deaf&&!m->pmic&&r==deaf_reg))m->r[r/2]=(m->r[r/2]&~mask)|(v&mask);
 return bad?-EIO:0;
}
static int regmap_write(struct regmap *m,unsigned r,unsigned v){return regmap_update_bits(m,r,~0U,v);}
#include "mt6582-mic.h"
static struct regmap afe,pmic,afe0,pmic0;
static void fresh(unsigned seed) {
 afe.pmic=false;pmic.pmic=true;
 for(unsigned i=0;i<0x8000/2;++i){seed=seed*1103515245+12345;afe.r[i]=seed^seed>>9;pmic.r[i]=(seed>>8)&0xffff;}
 afe0=afe;pmic0=pmic;op=fail=fail_to=0;
}
static bool same(void){return !memcmp(&afe,&afe0,sizeof(afe))&&!memcmp(&pmic,&pmic0,sizeof(pmic));}
'''


class Mic(unittest.TestCase):
    def run_c(self, source):
        with tempfile.TemporaryDirectory() as tmp:
            program = Path(tmp)/'test'
            program.with_suffix('.c').write_text(source)
            subprocess.run([*FLAGS, str(program.with_suffix('.c')), '-o', str(program)], check=True)
            subprocess.run([str(program)], check=True)

    def test_every_register_goes_back_after_any_failure(self):
        self.run_c(MAPS+r'''
int main(void) {
 int all=0;
 for(unsigned seed=1;seed<40;++seed) {
  struct mt6582_mic mic={.afe=&afe,.pmic=&pmic};
  fresh(seed);
  assert(!mt6582_mic_on(&mic,0x84000000,65536,1024)&&mic.n);
  all=op;
  assert(afe.r[AFE_VUL_BASE/2]==0x84000000&&afe.r[AFE_VUL_END/2]==0x8400ffff);
  assert((afe.r[AFE_CONN3/2]&0x3f)==9&&(afe.r[AFE_DAC_CON1/2]>>16&15)==10&&!(afe.r[AFE_DAC_CON1/2]&BIT(27)));
  assert(afe.r[AFE_ADDA_NEWIF_CFG0/2]==0x03f87201&&(afe.r[AFE_ADDA_UL_DL_CON0/2]&1));
  assert(pmic.r[0x4028/2]==0x3c2f&&pmic.r[0x700/2]==((pmic0.r[0x700/2]&0x8000)|0x79c0));
  assert((pmic.r[0x710/2]^pmic0.r[0x710/2]|8)==8&&(pmic.r[0x710/2]&8));
  assert((pmic.r[0x4016/2]>>8&1)!=(pmic.r[0x4016/2]&1));
  assert((afe.r[AFE_DAC_CON0/2]^afe0.r[AFE_DAC_CON0/2])==0); /* the trigger's */
  assert(!mt6582_mic_off(&mic)&&!mic.n&&same());
  assert(!mt6582_mic_off(&mic)&&same());
 }
 assert(all>60);
 /* One access fails, with and without its write arriving; the way back works. */
 for(late=0;late<2;++late)for(int at=1;at<=all;++at) {
  struct mt6582_mic mic={.afe=&afe,.pmic=&pmic};
  fresh(at);fail=fail_to=at;
  assert(mt6582_mic_on(&mic,0x84000000,65536,1024)==-EIO&&!mic.n&&same());
 }
 /* Two failures in a row on the way back are tried again; a dead bus is told. */
 late=0;
 for(int at=1;at<200;++at) {
  struct mt6582_mic mic={.afe=&afe,.pmic=&pmic};
  fresh(at);assert(!mt6582_mic_on(&mic,0x84000000,65536,1024));
  op=0;fail=at;fail_to=at+1;
  assert(!mt6582_mic_off(&mic)&&same());
 }
 struct mt6582_mic mic={.afe=&afe,.pmic=&pmic};
 fresh(3);assert(!mt6582_mic_on(&mic,0x84000000,65536,1024));
 op=0;fail=1;fail_to=1<<30;assert(mt6582_mic_off(&mic)==-EIO);
 /* A ring address that does not stick never records. */
 for(unsigned i=0;i<2;++i) {
  struct mt6582_mic m={.afe=&afe,.pmic=&pmic};
  fresh(5);afe.r[AFE_VUL_BASE/2]=afe0.r[AFE_VUL_BASE/2]=0x1000;afe.r[AFE_VUL_END/2]=afe0.r[AFE_VUL_END/2]=0x1fff;
  deaf=true;deaf_reg=i?AFE_VUL_END:AFE_VUL_BASE;
  assert(mt6582_mic_on(&m,0x84000000,65536,1024)==-EIO&&!m.n&&same());deaf=false;
 }
}''')

    def test_stream(self):
        source = (ROOT/'kernel/audio/mt6582-afe.c').read_text()
        names = ('mt6582_capture_stop', 'mt6582_capture_claim', 'mt6582_fm_trigger', 'mt6582_mic_quiet', 'mt6582_mic_open',
                 'mt6582_mic_params', 'mt6582_mic_prepare', 'mt6582_mic_free', 'mt6582_mic_close', 'mt6582_pointer')
        self.run_c(MAPS+r'''
#define SNDRV_PCM_TRIGGER_START 1
#define SNDRV_PCM_TRIGGER_RESUME 2
#define SNDRV_PCM_TRIGGER_STOP 3
#define SNDRV_PCM_TRIGGER_SUSPEND 4
#define SNDRV_PCM_STREAM_CAPTURE 1
#define SNDRV_PCM_HW_PARAM_BUFFER_BYTES 0
#define SNDRV_PCM_HW_PARAM_PERIOD_BYTES 0
#define SNDRV_PCM_HW_PARAM_PERIODS 0
#define SNDRV_PCM_FORMAT_S16_LE 2
#define WRITE_ONCE(a,b) ((a)=(b))
#define lower_32_bits(x) ((unsigned)(x))
#define bytes_to_frames(r,b) ((b)/4)
#define dev_err(d,...) (++complaints)
#define spin_lock_irqsave(p,f) do{(void)p;f=0;assert(!atomic);atomic=1;}while(0)
#define spin_unlock_irqrestore(p,f) do{(void)p;(void)f;assert(atomic);atomic=0;}while(0)
typedef unsigned long snd_pcm_uframes_t;
struct snd_pcm_hw_params {unsigned rate,channels,format,bytes;};
#define params_rate(p) ((p)->rate)
#define params_channels(p) ((p)->channels)
#define params_format(p) ((p)->format)
#define params_buffer_bytes(p) ((p)->bytes)
struct snd_pcm_runtime {unsigned period_size;unsigned long long dma_addr;unsigned dma_bytes;unsigned char *dma_area;};
struct snd_pcm_substream {struct snd_pcm_runtime *runtime;int stream;};
#define snd_pcm_lib_buffer_bytes(s) ((s)->runtime->dma_bytes)
struct mt6582_afe {void *dev;struct regmap *regmap;struct snd_pcm_substream *substream,*capture;int lock,irq;
 bool running,capturing;struct mt6582_mic mic;bool mic_owns;unsigned mic_stale;};
struct snd_soc_dai {struct mt6582_afe *afe;};
struct snd_soc_component {struct mt6582_afe *afe;};
#define snd_soc_dai_get_drvdata(d) ((d)->afe)
#define snd_soc_component_get_drvdata(d) ((d)->afe)
static int complaints,slept,mt6582_fm_hw;
static struct regmap *mt6582_pmic(void){return &pmic;}
static void synchronize_irq(int irq){assert(!atomic);}
static void msleep(unsigned ms){assert(!atomic);slept+=ms;}
#define snd_soc_set_runtime_hwparams(s,h) ((void)(h))
#define snd_pcm_hw_constraint_step(r,c,p,s) 1
#define snd_pcm_hw_constraint_integer(r,p) 1
'''+''.join(function(source, name) for name in names)+r'''
int main(void) {
 static unsigned char ring[65536],other[32768];
 struct snd_pcm_runtime rt={1024,0x84000000,sizeof(ring),ring};
 struct snd_pcm_substream sub={&rt,SNDRV_PCM_STREAM_CAPTURE},radio={&rt,SNDRV_PCM_STREAM_CAPTURE};
 struct mt6582_afe a={.regmap=&afe};struct snd_soc_dai dai={&a};struct snd_soc_component c={&a};
 struct snd_pcm_hw_params good={48000,2,SNDRV_PCM_FORMAT_S16_LE,sizeof(ring)},bad=good;
 fresh(9);afe.r[AFE_DAC_CON0/2]=afe0.r[AFE_DAC_CON0/2]=AFE_ON|DL1_ON;afe.r[AFE_IRQ_CON/2]=afe0.r[AFE_IRQ_CON/2]=0x91;
 afe.r[AFE_IRQ_CLR/2]=afe0.r[AFE_IRQ_CLR/2]=IRQ2;afe.r[AFE_VUL_CUR/2]=afe0.r[AFE_VUL_CUR/2]=0x84000100;
 /* The radio and the microphone exclude each other. */
 assert(!mt6582_capture_claim(&a,&radio,false)&&mt6582_mic_open(&sub,&dai)==-EBUSY&&a.capture==&radio&&!a.mic_owns);
 a.capture=NULL;
 assert(!mt6582_mic_open(&sub,&dai)&&a.mic_owns&&mt6582_capture_claim(&a,&radio,false)==-EBUSY&&a.mic_owns);
 bad.rate=44100;assert(mt6582_mic_params(&sub,&bad,&dai)==-EINVAL);
 bad=good;bad.channels=1;assert(mt6582_mic_params(&sub,&bad,&dai)==-EINVAL);
 assert(!mt6582_mic_params(&sub,&good,&dai)&&same()); /* no microphone before prepare */
 memset(ring,7,sizeof(ring));
 assert(!mt6582_mic_prepare(&sub,&dai)&&slept==50&&(pmic.r[0x710/2]&8));
 for(unsigned i=0;i<sizeof(ring);++i)assert(!ring[i]);
 assert(!mt6582_fm_trigger(&sub,SNDRV_PCM_TRIGGER_START,&dai)&&a.capturing);
 assert(afe.r[AFE_DAC_CON0/2]==(AFE_ON|DL1_ON|VUL_ON));
 assert((afe.r[AFE_IRQ_CON/2]&0xfff)==(0xa91|IRQ2)); /* playback's half untouched */
 assert(!mt6582_pointer(&c,&sub)); /* a position left from before */
 afe.r[AFE_VUL_CUR/2]=0x84000200;assert(mt6582_pointer(&c,&sub)==128);
 afe.r[AFE_VUL_CUR/2]=0x84000100;assert(mt6582_pointer(&c,&sub)==64);
 afe.r[AFE_AWB_CUR/2]=0x84000400;a.mic_owns=false;assert(mt6582_pointer(&c,&radio)==256);a.mic_owns=true;
 assert(!mt6582_fm_trigger(&sub,SNDRV_PCM_TRIGGER_STOP,&dai)&&afe.r[AFE_DAC_CON0/2]==(AFE_ON|DL1_ON));
 /* An overrun prepares again without another wait. */
 assert(!mt6582_mic_prepare(&sub,&dai)&&slept==50);
 /* Set up again with another ring and no hw_free in between. */
 assert(!mt6582_mic_params(&sub,&good,&dai)&&!a.mic.n);
 rt.dma_addr=0x85000000;rt.dma_bytes=sizeof(other);rt.dma_area=other;
 assert(!mt6582_mic_prepare(&sub,&dai)&&afe.r[AFE_VUL_BASE/2]==0x85000000&&afe.r[AFE_VUL_END/2]==0x85007fff);
 assert(!mt6582_fm_trigger(&sub,SNDRV_PCM_TRIGGER_START,&dai));
 mt6582_mic_close(&sub,&dai);
 afe.r[AFE_VUL_CUR/2]=afe0.r[AFE_VUL_CUR/2];afe.r[AFE_AWB_CUR/2]=afe0.r[AFE_AWB_CUR/2];
 assert(!a.capture&&!complaints&&same());
}''')


if __name__ == '__main__':
    unittest.main()
