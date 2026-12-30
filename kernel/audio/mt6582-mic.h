/* SPDX-License-Identifier: GPL-2.0-only */
/* The built-in microphone: MT6323 input AIN0 -> ADDA uplink -> I03/I04 -> O09/O10 -> VUL (memif 3).
 * Register facts, no code taken: MediaTek's MT6582 3.10 kernel (AudDrv_Afe.h, AudDrv_Ana.h,
 * upmu_hw.h) and its MT8127 driver for the same MT6323 (mt_soc_codec_63xx.c, mt_soc_afe_control.c).
 * Heard on a Y2 with these steps, 2026-12-30: left is AIN0, right the open input AIN1.
 * Every step keeps the old bits; mt6582_mic_off() puts them back. */
#ifndef MT6582_MIC_H
#define MT6582_MIC_H
#define AFE_CONN3 0x002c
#define AFE_VUL_BASE 0x0080
#define AFE_VUL_END 0x0088
#define AFE_VUL_CUR 0x008c
#define AFE_ADDA_UL_SRC_CON0 0x0114
#define AFE_ADDA_TOP_CON0 0x0120
#define AFE_ADDA_UL_DL_CON0 0x0124
#define AFE_ADDA_NEWIF_CFG0 0x0138
#define AFE_ADDA_NEWIF_CFG1 0x013c
#define MIC_RATE 48000

struct mt6582_mic {
	struct regmap *afe, *pmic;
	unsigned n;
	struct { struct regmap *map; unsigned reg, mask, before; } done[32];
};

static int mt6582_mic_do(struct mt6582_mic *mic, struct regmap *map, unsigned reg, unsigned mask,
			 unsigned val)
{
	int ret;

	if (mic->n == sizeof(mic->done) / sizeof(*mic->done))
		return -ENOMEM;
	ret = regmap_read(map, reg, &mic->done[mic->n].before);
	if (ret)
		return ret;
	mic->done[mic->n].map = map;
	mic->done[mic->n].reg = reg;
	mic->done[mic->n].mask = mask;
	mic->n++; /* before the write: one that fails may have arrived */
	return regmap_update_bits(map, reg, mask, val);
}

/* Newest first, past errors; the first error is returned. */
static int mt6582_mic_off(struct mt6582_mic *mic)
{
	int first = 0;

	while (mic->n) {
		unsigned i = --mic->n, now;
		int ret = -EIO;

		for (unsigned try = 0; ret && try < 3; try++) {
			ret = regmap_update_bits(mic->done[i].map, mic->done[i].reg,
						 mic->done[i].mask, mic->done[i].before);
			if (!ret)
				ret = regmap_read(mic->done[i].map, mic->done[i].reg, &now);
			if (!ret && ((now ^ mic->done[i].before) & mic->done[i].mask))
				ret = -EIO;
		}
		first = first ?: ret;
	}
	return first;
}

/* All but the memory path itself (VUL_ON, IRQ2): the stream's trigger. */
static int mt6582_mic_on(struct mt6582_mic *mic, unsigned base, unsigned bytes, unsigned period)
{
	const struct { bool pmic; unsigned reg, mask, val; } steps[] = {
		{ false, AUDIO_TOP_CON0, 0x0f000020, 0 }, /* PDN_ADC off */
		{ false, AFE_VUL_BASE, 0xffffffff, base },
		{ false, AFE_VUL_END, 0xffffffff, base + bytes - 1 },
		{ false, AFE_DAC_CON1, 0x080f0000, 10U << 16 }, /* VUL 48 kHz, stereo */
		{ false, AFE_CONN3, 0x0000003f, 0x00000009 }, /* I03 -> O09, I04 -> O10 */
		{ false, AFE_IRQ_CNT2, 0x3ffff, period },
		{ false, AFE_IRQ_CON, 0xf00, 10U << 8 },
		{ false, AFE_ADDA_TOP_CON0, 0x00000001, 0 },
		{ false, AFE_ADDA_UL_SRC_CON0, 0x001e0000, 0x001e0000 }, /* 48 kHz */
		{ false, AFE_ADDA_NEWIF_CFG0, 0xffffffff, 0x03f87201 },
		{ false, AFE_ADDA_NEWIF_CFG1, 0x00000c00, 0x00000c00 },
		{ true, 0x0102, 0x0001, 0x0001 }, /* TOP_CKPDN0: audio clock squarer on */
		{ true, 0x0108, 0x0100, 0 }, /* TOP_CKPDN1: audio 26 MHz on */
		{ true, 0x4028, 0xffff, 0x3c2f }, /* ABB_AFE_PMIC_NEWIF_CFG2: 48 kHz */
		{ true, 0x4002, 0x0010, 0x0010 }, /* ABB_AFE_CON1: 48 kHz */
		{ true, 0x4016, 0x0100, 0 }, /* ABB_AFE_CON11: value below */
		{ true, 0x4000, 0x0002, 0x0002 }, /* ABB_AFE_CON0: uplink */
		{ true, 0x0700, 0x0070, 4U << 4 }, /* AUDTOP_CON0: left 18 dB */
		{ true, 0x0702, 0x0700, 4U << 8 }, /* AUDTOP_CON1: right 18 dB */
		{ true, 0x0700, 0x7f80, 0x7800 }, /* left references */
		{ true, 0x0704, 0x00ff, 0x00f0 }, /* AUDTOP_CON2: right references */
		{ true, 0x0706, 0x0300, 0 }, /* AUDTOP_CON3 */
		{ true, 0x0700, 0x000f, 0 }, /* left: AIN0 */
		{ true, 0x0702, 0x00f0, 0x0010 }, /* right: AIN1 */
		{ true, 0x0710, 0x0008, 0x0008 }, /* AUDTOP_CON8: microphone supply */
		{ true, 0x0700, 0x0180, 0x0180 }, /* left ADC, preamplifier */
		{ true, 0x0704, 0x0003, 0x0003 }, /* right ADC, preamplifier */
		{ false, AFE_ADDA_UL_SRC_CON0, 0x00000001, 1 },
		{ false, AFE_ADDA_UL_DL_CON0, 0x00000001, 1 },
	};
	unsigned now;
	int ret = 0;

	for (unsigned i = 0; !ret && i < sizeof(steps) / sizeof(*steps); i++) {
		unsigned val = steps[i].val;

		if (steps[i].reg == 0x4016) { /* a request: bit 8 has to differ from bit 0 */
			ret = regmap_read(mic->pmic, 0x4016, &now);
			val = ret || (now & 1) ? 0 : 0x0100;
		}
		if (!ret)
			ret = mt6582_mic_do(mic, steps[i].pmic ? mic->pmic : mic->afe,
					    steps[i].reg, steps[i].mask, val);
	}
	/* The ring's address has to stand, or the controller writes elsewhere. */
	if (!ret)
		ret = regmap_read(mic->afe, AFE_VUL_BASE, &now);
	if (!ret && now != base)
		ret = -EIO;
	if (!ret)
		ret = regmap_read(mic->afe, AFE_VUL_END, &now);
	if (!ret && (now | 15) != base + bytes - 1)
		ret = -EIO;
	if (ret)
		mt6582_mic_off(mic);
	return ret;
}
#endif
