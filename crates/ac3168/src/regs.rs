//! Register addresses, bits and firmware command numbers for Intel's 7000
//! family, which the 3168 belongs to.
//!
//! The values come from OpenBSD's `sys/dev/pci/if_iwmreg.h`, which is under a
//! BSD licence (see `NOTICE.md`). They were extracted by a C program that
//! printed each macro, not typed by hand. Names lose their `IWM_` prefix.

#![allow(dead_code)]

pub const CSR_HW_IF_CONFIG_REG: u32 = 0x0;
pub const CSR_INT_COALESCING: u32 = 0x4;
pub const CSR_INT: u32 = 0x8;
pub const CSR_INT_MASK: u32 = 0xc;
pub const CSR_FH_INT_STATUS: u32 = 0x10;
pub const CSR_RESET: u32 = 0x20;
pub const CSR_GP_CNTRL: u32 = 0x24;
pub const CSR_HW_REV: u32 = 0x28;
pub const CSR_GIO_REG: u32 = 0x3c;
pub const CSR_UCODE_DRV_GP1_CLR: u32 = 0x5c;
pub const CSR_MBOX_SET_REG: u32 = 0x88;
pub const CSR_MAC_SHADOW_REG_CTRL: u32 = 0xa8;
pub const CSR_GIO_CHICKEN_BITS: u32 = 0x100;
pub const CSR_DBG_HPET_MEM_REG: u32 = 0x240;
pub const CSR_DBG_LINK_PWR_MGMT_REG: u32 = 0x250;
pub const CSR_DBG_HPET_MEM_REG_VAL: u32 = 0xffff0000;
pub const CSR_GIO_REG_VAL_L0S_ENABLED: u32 = 0x2;
pub const CSR_GIO_CHICKEN_BITS_REG_BIT_DIS_L0S_EXIT_TIMER: u32 = 0x20000000;
pub const CSR_GIO_CHICKEN_BITS_REG_BIT_L1A_NO_L0S_RX: u32 = 0x800000;
pub const CSR_HW_IF_CONFIG_REG_BIT_HAP_WAKE_L1A: u32 = 0x80000;
pub const CSR_HW_IF_CONFIG_REG_BIT_NIC_READY: u32 = 0x400000;
pub const CSR_HW_IF_CONFIG_REG_PREPARE: u32 = 0x8000000;
pub const CSR_HW_IF_CONFIG_REG_ENABLE_PME: u32 = 0x10000000;
pub const CSR_HW_IF_CONFIG_REG_MSK_MAC_DASH: u32 = 0x3;
pub const CSR_HW_IF_CONFIG_REG_MSK_MAC_STEP: u32 = 0xc;
pub const CSR_HW_IF_CONFIG_REG_MSK_PHY_STEP: u32 = 0xc000;
pub const CSR_HW_IF_CONFIG_REG_MSK_PHY_DASH: u32 = 0x3000;
pub const CSR_HW_IF_CONFIG_REG_MSK_PHY_TYPE: u32 = 0xc00;
pub const CSR_HW_IF_CONFIG_REG_BIT_RADIO_SI: u32 = 0x200;
pub const CSR_HW_IF_CONFIG_REG_BIT_MAC_SI: u32 = 0x100;
pub const CSR_HW_IF_CONFIG_REG_POS_MAC_STEP: u32 = 0x2;
pub const CSR_HW_IF_CONFIG_REG_POS_MAC_DASH: u32 = 0x0;
pub const CSR_HW_IF_CONFIG_REG_POS_PHY_TYPE: u32 = 0xa;
pub const CSR_HW_IF_CONFIG_REG_POS_PHY_STEP: u32 = 0xe;
pub const CSR_HW_IF_CONFIG_REG_POS_PHY_DASH: u32 = 0xc;
pub const CSR_GP_CNTRL_REG_FLAG_MAC_ACCESS_REQ: u32 = 0x8;
pub const CSR_GP_CNTRL_REG_VAL_MAC_ACCESS_EN: u32 = 0x1;
pub const CSR_GP_CNTRL_REG_FLAG_MAC_CLOCK_READY: u32 = 0x1;
pub const CSR_GP_CNTRL_REG_FLAG_GOING_TO_SLEEP: u32 = 0x10;
pub const CSR_GP_CNTRL_REG_FLAG_INIT_DONE: u32 = 0x4;
pub const CSR_GP_CNTRL_REG_FLAG_HW_RF_KILL_SW: u32 = 0x8000000;
pub const CSR_RESET_LINK_PWR_MGMT_DISABLED: u32 = 0x80000000;
pub const CSR_RESET_REG_FLAG_SW_RESET: u32 = 0x80;
pub const CSR_RESET_REG_FLAG_STOP_MASTER: u32 = 0x200;
pub const CSR_RESET_REG_FLAG_MASTER_DISABLED: u32 = 0x100;
pub const CSR_MBOX_SET_REG_OS_ALIVE: u32 = 0x20;
pub const CSR_UCODE_SW_BIT_RFKILL: u32 = 0x2;
pub const CSR_UCODE_DRV_GP1_BIT_CMD_BLOCKED: u32 = 0x4;
pub const CSR_INT_BIT_FH_TX: u32 = 0x8000000;
pub const CSR_INT_BIT_SW_ERR: u32 = 0x2000000;
pub const CSR_INT_BIT_HW_ERR: u32 = 0x20000000;
pub const CSR_INT_BIT_RF_KILL: u32 = 0x80;
pub const CSR_FH_INT_TX_MASK: u32 = 0x3;
pub const HBUS_TARG_MEM_RADDR: u32 = 0x40c;
pub const HBUS_TARG_MEM_WADDR: u32 = 0x410;
pub const HBUS_TARG_MEM_WDAT: u32 = 0x418;
pub const HBUS_TARG_MEM_RDAT: u32 = 0x41c;
pub const HBUS_TARG_PRPH_WADDR: u32 = 0x444;
pub const HBUS_TARG_PRPH_RADDR: u32 = 0x448;
pub const HBUS_TARG_PRPH_WDAT: u32 = 0x44c;
pub const HBUS_TARG_PRPH_RDAT: u32 = 0x450;
pub const HBUS_TARG_WRPTR: u32 = 0x460;
pub const HOST_INT_TIMEOUT_DEF: u32 = 0x40;
pub const APMG_CLK_EN_REG: u32 = 0x3004;
pub const APMG_CLK_DIS_REG: u32 = 0x3008;
pub const APMG_CLK_VAL_DMA_CLK_RQT: u32 = 0x200;
pub const APMG_PS_CTRL_REG: u32 = 0x300c;
pub const APMG_PS_CTRL_EARLY_PWR_OFF_RESET_DIS: u32 = 0x400000;
pub const APMG_PS_CTRL_MSK_PWR_SRC: u32 = 0x3000000;
pub const APMG_PS_CTRL_VAL_PWR_SRC_VMAIN: u32 = 0x0;
pub const APMG_PCIDEV_STT_REG: u32 = 0x3010;
pub const APMG_PCIDEV_STT_VAL_L1_ACT_DIS: u32 = 0x800;
pub const APMG_RTC_INT_STT_REG: u32 = 0x301c;
pub const APMG_RTC_INT_STT_RFKILL: u32 = 0x10000000;
pub const LMPM_CHICK: u32 = 0xa01ff8;
pub const LMPM_CHICK_EXTENDED_ADDR_SPACE: u32 = 0x1;
pub const FW_MEM_EXTENDED_START: u32 = 0x40000;
pub const FW_MEM_EXTENDED_END: u32 = 0x57fff;
pub const SCD_SRAM_BASE_ADDR: u32 = 0xa02c00;
pub const SCD_DRAM_BASE_ADDR: u32 = 0xa02c08;
pub const SCD_TXFACT: u32 = 0xa02c10;
pub const SCD_GP_CTRL: u32 = 0xa02da8;
pub const SCD_GP_CTRL_AUTO_ACTIVE_MODE: u32 = 0x40000;
pub const SCD_GP_CTRL_ENABLE_31_QUEUES: u32 = 0x1;
pub const SCD_AGGR_SEL: u32 = 0xa02e48;
pub const SCD_CHAINEXT_EN: u32 = 0xa02e44;
pub const SCD_EN_CTRL: u32 = 0xa02e54;
pub const SCD_CONTEXT_MEM_LOWER_BOUND: u32 = 0x600;
pub const SCD_TRANS_TBL_MEM_UPPER_BOUND: u32 = 0x808;
pub const SCD_QUEUE_STTS_REG_POS_ACTIVE: u32 = 0x3;
pub const SCD_QUEUE_STTS_REG_POS_SCD_ACT_EN: u32 = 0x13;
pub const SCD_QUEUE_STTS_REG_POS_TXF: u32 = 0x0;
pub const SCD_QUEUE_STTS_REG_POS_WSL: u32 = 0x4;
pub const SCD_QUEUE_STTS_REG_MSK: u32 = 0x17f0000;
pub const FRAME_LIMIT: u32 = 0x40;
pub const FH_KW_MEM_ADDR_REG: u32 = 0x197c;
pub const FH_MEM_RCSR_CHNL0_CONFIG_REG: u32 = 0x1c00;
pub const FH_MEM_RCSR_CHNL0_RBDCB_WPTR: u32 = 0x1c08;
pub const FH_MEM_RCSR_CHNL0_FLUSH_RB_REQ: u32 = 0x1c10;
pub const FH_RSCSR_CHNL0_RDPTR: u32 = 0x1bcc;
pub const FH_RSCSR_CHNL0_RBDCB_BASE_REG: u32 = 0x1bc4;
pub const FH_RSCSR_CHNL0_STTS_WPTR_REG: u32 = 0x1bc0;
pub const FH_RSCSR_CHNL0_WPTR: u32 = 0x1bc8;
pub const FH_MEM_RSSR_RX_STATUS_REG: u32 = 0x1c44;
pub const FH_RSSR_CHNL0_RX_STATUS_CHNL_IDLE: u32 = 0x1000000;
pub const FH_RCSR_RX_CONFIG_CHNL_EN_ENABLE_VAL: u32 = 0x80000000;
pub const FH_RCSR_CHNL0_RX_IGNORE_RXF_EMPTY: u32 = 0x4;
pub const FH_RCSR_CHNL0_RX_CONFIG_IRQ_DEST_INT_HOST_VAL: u32 = 0x1000;
pub const FH_RCSR_RX_CONFIG_REG_IRQ_RBTH_POS: u32 = 0x4;
pub const FH_RCSR_RX_CONFIG_REG_VAL_RB_SIZE_4K: u32 = 0x0;
pub const FH_RCSR_RX_CONFIG_RBDCB_SIZE_POS: u32 = 0x14;
pub const RX_RB_TIMEOUT: u32 = 0x11;
pub const RX_QUEUE_SIZE_LOG: u32 = 0x8;
pub const FH_RSCSR_FRAME_SIZE_MSK: u32 = 0x3fff;
pub const FH_RSCSR_FRAME_INVALID: u32 = 0x55550000;
pub const FH_RSCSR_FRAME_ALIGN: u32 = 0x40;
pub const FH_TCSR_CHNL_NUM: u32 = 0x8;
pub const FH_TSSR_TX_STATUS_REG: u32 = 0x1eb0;
pub const FH_TX_CHICKEN_BITS_REG: u32 = 0x1e98;
pub const FH_TX_CHICKEN_BITS_SCD_AUTO_RETRY_EN: u32 = 0x2;
pub const FH_TCSR_TX_CONFIG_REG_VAL_DMA_CHNL_PAUSE: u32 = 0x0;
pub const FH_TCSR_TX_CONFIG_REG_VAL_DMA_CHNL_ENABLE: u32 = 0x80000000;
pub const FH_TCSR_TX_CONFIG_REG_VAL_DMA_CREDIT_ENABLE: u32 = 0x8;
pub const FH_TCSR_TX_CONFIG_REG_VAL_DMA_CREDIT_DISABLE: u32 = 0x0;
pub const FH_TCSR_TX_CONFIG_REG_VAL_CIRQ_HOST_ENDTFD: u32 = 0x100000;
pub const FH_TCSR_CHNL_TX_BUF_STS_REG_POS_TB_NUM: u32 = 0x14;
pub const FH_TCSR_CHNL_TX_BUF_STS_REG_POS_TB_IDX: u32 = 0xc;
pub const FH_TCSR_CHNL_TX_BUF_STS_REG_VAL_TFDB_VALID: u32 = 0x3;
pub const FH_MEM_TFDIB_REG1_ADDR_BITSHIFT: u32 = 0x1c;
pub const ALIVE: u32 = 0x1;
pub const REPLY_ERROR: u32 = 0x2;
pub const INIT_COMPLETE_NOTIF: u32 = 0x4;
pub const PHY_CONTEXT_CMD: u32 = 0x8;
pub const ADD_STA: u32 = 0x18;
pub const TX_CMD: u32 = 0x1c;
pub const SCD_QUEUE_CFG: u32 = 0x1d;
pub const MAC_CONTEXT_CMD: u32 = 0x28;
pub const BINDING_CONTEXT_CMD: u32 = 0x2b;
pub const TIME_QUOTA_CMD: u32 = 0x2c;
pub const PHY_CONFIGURATION_CMD: u32 = 0x6a;
pub const CALIB_RES_NOTIF_PHY_DB: u32 = 0x6b;
pub const PHY_DB_CMD: u32 = 0x6c;
pub const POWER_TABLE_CMD: u32 = 0x77;
pub const REPLY_THERMAL_MNG_BACKOFF: u32 = 0x7e;
pub const NVM_ACCESS_CMD: u32 = 0x88;
pub const TX_ANT_CONFIGURATION_CMD: u32 = 0x98;
pub const BT_CONFIG: u32 = 0x9b;
pub const MAC_PM_POWER_TABLE: u32 = 0xa9;
pub const REPLY_RX_PHY_CMD: u32 = 0xc0;
pub const REPLY_RX_MPDU_CMD: u32 = 0xc1;
pub const MCC_UPDATE_CMD: u32 = 0xc8;
pub const MCAST_FILTER_CMD: u32 = 0xd0;
pub const REPLY_SF_CFG_CMD: u32 = 0xd1;
pub const REPLY_BEACON_FILTERING_CMD: u32 = 0xd2;
pub const TEMP_REPORTING_THRESHOLDS_CMD: u32 = 0x4;
pub const PHY_OPS_GROUP: u32 = 0x4;
pub const DATA_PATH_GROUP: u32 = 0x5;
pub const DQA_ENABLE_CMD: u32 = 0x0;
pub const CMD_FAILED_MSK: u32 = 0x40;
pub const ALIVE_STATUS_OK: u32 = 0xcafe;
pub const DQA_CMD_QUEUE: u32 = 0x0;
pub const DQA_AUX_QUEUE: u32 = 0x1;
pub const DQA_INJECT_MONITOR_QUEUE: u32 = 0x2;
pub const TX_FIFO_BE: u32 = 0x1;
pub const TX_FIFO_BK: u32 = 0x0;
pub const TX_FIFO_VI: u32 = 0x2;
pub const TX_FIFO_VO: u32 = 0x3;
pub const TX_FIFO_MCAST: u32 = 0x5;
pub const TX_FIFO_CMD: u32 = 0x7;
pub const MAX_TID_COUNT: u32 = 0x8;
pub const TID_NON_QOS: u32 = 0x0;
pub const TX_CRC_SIZE: u32 = 0x4;
pub const TX_DELIMITER_SIZE: u32 = 0x4;
pub const TFD_QUEUE_SIZE_BC_DUP: u32 = 0x40;
pub const TFD_QUEUE_SIZE_MAX: u32 = 0x100;
pub const FW_CTXT_ACTION_ADD: u32 = 0x1;
pub const FW_CTXT_ACTION_MODIFY: u32 = 0x2;
pub const FW_CTXT_INVALID: u32 = 0xffffffff;
pub const FW_MAC_TYPE_LISTENER: u32 = 0x2;
pub const FW_MAC_TYPE_BSS_STA: u32 = 0x5;
pub const MAC_INDEX_AUX: u32 = 0x4;
pub const TSF_ID_A: u32 = 0x0;
pub const MAC_FILTER_IN_PROMISC: u32 = 0x1;
pub const MAC_FILTER_IN_CONTROL_AND_MGMT: u32 = 0x2;
pub const MAC_FILTER_ACCEPT_GRP: u32 = 0x4;
pub const MAC_FILTER_IN_BEACON: u32 = 0x40;
pub const MAC_FILTER_IN_PROBE_REQUEST: u32 = 0x1000;
pub const MAC_FILTER_IN_CRC32: u32 = 0x800;
pub const MAC_QOS_FLG_UPDATE_EDCA: u32 = 0x1;
pub const MAC_QOS_FLG_TGN: u32 = 0x2;
pub const MAX_BINDINGS: u32 = 0x4;
pub const MAX_QUOTA: u32 = 0x80;
pub const MAX_MACS_IN_BINDING: u32 = 0x3;
pub const ADD_STA_SUCCESS: u32 = 0x1;
pub const REMOVE_STA: u32 = 0x19;
pub const STA_MODIFY_ADD_BA_TID: u32 = 1 << 3;
pub const STA_MODIFY_REMOVE_BA_TID: u32 = 1 << 4;
pub const STA_MODE_MODIFY: u32 = 1;
pub const ADD_STA_STATUS_MASK: u32 = 0xff;
pub const STA_FLG_FAT_EN_MSK: u32 = 0xc000000;
pub const STA_FLG_MIMO_EN_MSK: u32 = 0x30000000;
pub const PHY_BAND_24: u32 = 0x1;
pub const PHY_BAND_5: u32 = 0x0;
pub const PHY_VHT_CHANNEL_MODE20: u32 = 0x0;
pub const PHY_VHT_CTRL_POS_1_BELOW: u32 = 0x0;
pub const PHY_RX_CHAIN_VALID_POS: u32 = 0x1;
pub const PHY_RX_CHAIN_CNT_POS: u32 = 0xa;
pub const PHY_RX_CHAIN_MIMO_CNT_POS: u32 = 0xc;
pub const BT_COEX_WIFI: u32 = 0x3;
pub const BT_COEX_HIGH_BAND_RET: u32 = 0x10;
pub const MCC_SOURCE_GET_CURRENT: u32 = 0x10;
pub const MCC_SOURCE_WIFI: u32 = 0x5;
pub const SF_FULL_ON: u32 = 0x1;
pub const SF_INIT_OFF: u32 = 0x3;
pub const SF_W_MARK_SCAN: u32 = 0x1000;
pub const SF_W_MARK_MIMO2: u32 = 0x2000;
pub const SF_W_MARK_LEGACY: u32 = 0x1000;
pub const SF_LONG_DELAY_AGING_TIMER: u32 = 0xf4240;
pub const SF_NUM_SCENARIO: u32 = 0x5;
pub const SF_SINGLE_UNICAST_AGING_TIMER: u32 = 0x7e0;
pub const SF_SINGLE_UNICAST_IDLE_TIMER: u32 = 0x140;
pub const SF_AGG_UNICAST_AGING_TIMER: u32 = 0x7e0;
pub const SF_AGG_UNICAST_IDLE_TIMER: u32 = 0x140;
pub const SF_MCAST_AGING_TIMER: u32 = 0x2720;
pub const SF_MCAST_IDLE_TIMER: u32 = 0x7e0;
pub const SF_BA_AGING_TIMER: u32 = 0x7e0;
pub const SF_BA_IDLE_TIMER: u32 = 0x140;
pub const SF_TX_RE_AGING_TIMER: u32 = 0x7e0;
pub const SF_TX_RE_IDLE_TIMER: u32 = 0x140;
pub const SF_SINGLE_UNICAST_AGING_TIMER_DEF: u32 = 0x190;
pub const SF_SINGLE_UNICAST_IDLE_TIMER_DEF: u32 = 0xa0;
pub const TX_CMD_FLG_ACK: u32 = 0x8;
pub const TX_CMD_FLG_BT_DIS: u32 = 0x1000;
pub const TX_CMD_FLG_MH_PAD: u32 = 0x100000;
pub const TX_CMD_OFFLD_PAD: u32 = 0x2000;
pub const TX_CMD_LIFE_TIME_INFINITE: u32 = 0xffffffff;
pub const RTS_DFAULT_RETRY_LIMIT: u32 = 0x3;
pub const MGMT_DFAULT_RETRY_LIMIT: u32 = 0x3;
pub const DEFAULT_TX_RETRY: u32 = 0xf;
pub const TX_STATUS_MSK: u32 = 0xff;
pub const TX_STATUS_SUCCESS: u32 = 0x1;
pub const TX_STATUS_DIRECT_DONE: u32 = 0x2;
pub const RATE_MCS_ANT_A_MSK: u32 = 0x4000;
pub const RATE_MCS_HT_MSK: u32 = 0x100;
pub const RATE_MCS_SGI_MSK: u32 = 0x2000;
pub const RATE_MCS_CCK_MSK: u32 = 0x200;
pub const RATE_6M_PLCP: u32 = 0xd;
pub const RATE_9M_PLCP: u32 = 0xf;
pub const RATE_12M_PLCP: u32 = 0x5;
pub const RATE_18M_PLCP: u32 = 0x7;
pub const RATE_24M_PLCP: u32 = 0x9;
pub const RATE_36M_PLCP: u32 = 0xb;
pub const RATE_48M_PLCP: u32 = 0x1;
pub const RATE_54M_PLCP: u32 = 0x3;
pub const RX_MPDU_RES_STATUS_CRC_OK: u32 = 0x1;
pub const RX_MPDU_RES_STATUS_OVERRUN_OK: u32 = 0x2;
pub const RX_INFO_ENERGY_ANT_ABC_IDX: u32 = 0x1;
pub const PHY_DB_CFG: u32 = 0x1;
pub const PHY_DB_CALIB_NCH: u32 = 0x2;
pub const PHY_DB_CALIB_CHG_PAPD: u32 = 0x4;
pub const PHY_DB_CALIB_CHG_TXP: u32 = 0x5;
pub const NVM_SECTION_TYPE_HW: u32 = 0x0;
pub const NVM_SECTION_TYPE_SW: u32 = 0x1;
pub const NVM_SECTION_TYPE_REGULATORY_SDP: u32 = 0x8;
pub const HW_ADDR: u32 = 0x15;
pub const NVM_CHANNEL_VALID: u32 = 0x1;
pub const NVM_CHANNEL_IBSS: u32 = 0x2;
pub const NVM_CHANNEL_ACTIVE: u32 = 0x8;
pub const NVM_CHANNEL_RADAR: u32 = 0x10;
pub const FW_PHY_CFG_TX_CHAIN: u32 = 0xf0000;
pub const FW_PHY_CFG_TX_CHAIN_POS: u32 = 0x10;
pub const FW_PHY_CFG_RX_CHAIN: u32 = 0xf00000;
pub const FW_PHY_CFG_RX_CHAIN_POS: u32 = 0x14;
pub const UCODE_TLV_CAPA_LAR_SUPPORT: u32 = 0x1;
pub const UCODE_TLV_CAPA_LAR_SUPPORT_V3: u32 = 0x49;
pub const UCODE_TLV_CAPA_CT_KILL_BY_FW: u32 = 0x4a;
pub const UCODE_TLV_CAPA_DQA_SUPPORT: u32 = 0xc;
pub const UCODE_TLV_API_STA_TYPE: u32 = 0x1e;
pub const UCODE_TLV_API_QUOTA_LOW_LATENCY: u32 = 0x26;

/// Where the base address of a TX queue's descriptor ring goes.
pub const fn fh_mem_cbbc_queue(q: u32) -> u32 {
    match q {
        0..=15 => 0x19d0 + 4 * q,
        16..=19 => 0x1bf0 + 4 * (q - 16),
        _ => 0x1b20 + 4 * (q - 20),
    }
}
pub const fn fh_tcsr_tx_config(ch: u32) -> u32 {
    0x1d00 + 0x20 * ch
}
pub const fn fh_tcsr_tx_buf_sts(ch: u32) -> u32 {
    0x1d08 + 0x20 * ch
}
pub const fn fh_tssr_chnl_idle(ch: u32) -> u32 {
    1 << (16 + ch)
}
/// The DMA channel that carries the firmware into the card.
pub const FH_SRVC_CHNL: u32 = 9;
pub const FH_SRVC_CHNL_SRAM_ADDR: u32 = 0x19c8;
pub const FH_SRVC_TFDIB_CTRL0: u32 = 0x1948;
pub const FH_SRVC_TFDIB_CTRL1: u32 = 0x194c;
pub const fn scd_queue_rdptr(q: u32) -> u32 {
    0xa02c68 + 4 * q
}
pub const fn scd_queue_status_bits(q: u32) -> u32 {
    0xa02d0c + 4 * q
}
pub const fn scd_context_queue_offset(q: u32) -> u32 {
    0x600 + 8 * q
}

/// The auxiliary station the firmware wants before anything else.
pub const AUX_STA_ID: u8 = 1;
/// The station that owns the injection queue.
pub const MONITOR_STA_ID: u8 = 2;

/// The channels the regulatory words in the NVM stand for, in order.
pub const NVM_CHANNELS: [u8; 39] = [
    1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 36, 40, 44, 48, 52, 56, 60, 64, 100, 104, 108,
    112, 116, 120, 124, 128, 132, 136, 140, 144, 149, 153, 157, 161, 165,
];
