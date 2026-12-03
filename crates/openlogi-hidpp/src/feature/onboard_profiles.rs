//! Implements the `OnboardProfiles` feature (ID `0x8100`).
//!
//! Reverse-engineered (libratbag), checked on a G502 LIGHTSPEED. Never writes flash.

use std::num::NonZeroU8;

use num_enum::{IntoPrimitive, TryFromPrimitive};
use openlogi_hidpp_derive::Feature;

use crate::{feature::FeatureEndpoint, protocol::v20::Hidpp20Error};

const FN_GET_INFO: u8 = 0;
const FN_SET_MODE: u8 = 1;
const FN_GET_MODE: u8 = 2;
const FN_SET_CURRENT_PROFILE: u8 = 3;
const FN_GET_CURRENT_PROFILE: u8 = 4;
const FN_MEMORY_READ: u8 = 5;

const USER_DIRECTORY_SECTOR: u16 = 0x0000;
const ROM_DIRECTORY_SECTOR: u16 = 0x0100;
const READ_CHUNK: u16 = 16;
// UTF-16LE name in profile formats 2–5.
const NAME_OFFSET: u16 = 0xa0;
const NAME_LEN: usize = 48;
// What G HUB writes into an unnamed profile.
const UNNAMED_PLACEHOLDER: &str = "PROFILE_NAME_DEFAULT";

/// Implements the `OnboardProfiles` / `0x8100` feature.
#[derive(Clone, Feature)]
#[creatable(id = 0x8100, version = 0)]
pub struct OnboardProfilesFeature {
    /// The endpoint this feature talks to.
    endpoint: FeatureEndpoint,
}

/// Who owns buttons, DPI levels and report rate.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, IntoPrimitive, TryFromPrimitive)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[repr(u8)]
pub enum OnboardMode {
    /// The active profile.
    Onboard = 1,
    /// The host; report rate is only writable here.
    Host = 2,
}

/// The static description `getInfo` returns.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct OnboardProfilesInfo {
    /// Memory model identifier.
    pub memory_model: u8,
    /// Layout version of a stored profile.
    pub profile_format: u8,
    /// Layout version of a stored macro.
    pub macro_format: u8,
    /// Number of user profile slots.
    pub profile_count: u8,
    /// Number of factory profiles.
    pub profile_count_oob: u8,
    /// Number of buttons a profile binds.
    pub button_count: u8,
    /// Number of writable sectors.
    pub sector_count: u8,
    /// Size of one sector in bytes.
    pub sector_size: u16,
}

/// One entry of the profile directory.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct ProfileEntry {
    /// 1-based index.
    pub index: NonZeroU8,
    /// Flash sector.
    pub sector: u16,
    /// Whether it can be made current.
    pub enabled: bool,
}

impl OnboardProfilesFeature {
    /// Reads the feature's static description.
    pub async fn get_info(&self) -> Result<OnboardProfilesInfo, Hidpp20Error> {
        let payload = self
            .endpoint
            .call(FN_GET_INFO, [0; 3])
            .await?
            .extend_payload();
        Ok(info_from_payload(&payload))
    }

    /// Reads the mode.
    pub async fn get_mode(&self) -> Result<OnboardMode, Hidpp20Error> {
        let payload = self
            .endpoint
            .call(FN_GET_MODE, [0; 3])
            .await?
            .extend_payload();
        OnboardMode::try_from(payload[0]).map_err(|_| Hidpp20Error::UnsupportedResponse)
    }

    /// Sets the mode until the next power cycle.
    pub async fn set_mode(&self, mode: OnboardMode) -> Result<(), Hidpp20Error> {
        self.endpoint
            .call(FN_SET_MODE, [u8::from(mode), 0, 0])
            .await?;
        Ok(())
    }

    /// The active profile's 1-based index, or `None` in host mode.
    pub async fn get_current_profile(&self) -> Result<Option<NonZeroU8>, Hidpp20Error> {
        let payload = self
            .endpoint
            .call(FN_GET_CURRENT_PROFILE, [0; 3])
            .await?
            .extend_payload();
        Ok(NonZeroU8::new(payload[1]))
    }

    /// Makes the enabled profile `index` (1-based) current.
    pub async fn set_current_profile(&self, index: NonZeroU8) -> Result<(), Hidpp20Error> {
        self.endpoint
            .call(FN_SET_CURRENT_PROFILE, [0, index.get(), 0])
            .await?;
        Ok(())
    }

    /// Reads 16 bytes of profile memory.
    pub async fn read_memory(&self, sector: u16, offset: u16) -> Result<[u8; 16], Hidpp20Error> {
        let [sector_hi, sector_lo] = sector.to_be_bytes();
        let [offset_hi, offset_lo] = offset.to_be_bytes();
        let mut args = [0; 16];
        args[..4].copy_from_slice(&[sector_hi, sector_lo, offset_hi, offset_lo]);
        Ok(self
            .endpoint
            .call_long(FN_MEMORY_READ, args)
            .await?
            .extend_payload())
    }

    /// Reads the user directory, or the factory one if blank.
    pub async fn read_directory(
        &self,
        info: &OnboardProfilesInfo,
    ) -> Result<Vec<ProfileEntry>, Hidpp20Error> {
        let user = self
            .read_directory_sector(USER_DIRECTORY_SECTOR, info)
            .await?;
        if !user.is_empty() {
            return Ok(user);
        }
        self.read_directory_sector(ROM_DIRECTORY_SECTOR, info).await
    }

    async fn read_directory_sector(
        &self,
        sector: u16,
        info: &OnboardProfilesInfo,
    ) -> Result<Vec<ProfileEntry>, Hidpp20Error> {
        let slots = usize::from(info.profile_count.max(info.profile_count_oob));
        let mut bytes = Vec::with_capacity(slots * 4 + 16);
        let mut offset = 0;
        while bytes.len() < slots * 4 {
            bytes.extend_from_slice(&self.read_memory(sector, offset).await?);
            offset += READ_CHUNK;
        }
        Ok(directory_from_bytes(&bytes, slots))
    }

    /// The name stored in `sector`, if any.
    pub async fn read_profile_name(
        &self,
        info: &OnboardProfilesInfo,
        sector: u16,
    ) -> Result<Option<String>, Hidpp20Error> {
        if !(2..=5).contains(&info.profile_format) {
            return Ok(None);
        }
        let mut bytes = Vec::with_capacity(NAME_LEN);
        let mut offset = NAME_OFFSET;
        while bytes.len() < NAME_LEN {
            bytes.extend_from_slice(&self.read_memory(sector, offset).await?);
            offset += READ_CHUNK;
        }
        Ok(name_from_bytes(&bytes[..NAME_LEN]))
    }
}

fn info_from_payload(payload: &[u8; 16]) -> OnboardProfilesInfo {
    OnboardProfilesInfo {
        memory_model: payload[0],
        profile_format: payload[1],
        macro_format: payload[2],
        profile_count: payload[3],
        profile_count_oob: payload[4],
        button_count: payload[5],
        sector_count: payload[6],
        sector_size: u16::from_be_bytes([payload[7], payload[8]]),
    }
}

// Entries are `sector` (BE), `enabled`, reserved; `0xffff` ends the list.
fn directory_from_bytes(bytes: &[u8], max_entries: usize) -> Vec<ProfileEntry> {
    bytes
        .as_chunks::<4>()
        .0
        .iter()
        .take(max_entries)
        .map_while(|&[sector_hi, sector_lo, enabled, _]| {
            let sector = u16::from_be_bytes([sector_hi, sector_lo]);
            (sector != 0xffff).then_some((sector, enabled))
        })
        .filter_map(|(sector, enabled)| {
            let index = NonZeroU8::new(u8::try_from(sector & 0x00ff).ok()?)?;
            Some(ProfileEntry {
                index,
                sector,
                enabled: enabled != 0,
            })
        })
        .collect()
}

fn name_from_bytes(bytes: &[u8]) -> Option<String> {
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&unit| u16::from_le_bytes(unit))
        .take_while(|&unit| unit != 0 && unit != 0xffff)
        .collect();
    let name = String::from_utf16_lossy(&units);
    let name = name.trim();
    (!name.is_empty() && name != UNNAMED_PLACEHOLDER).then(|| name.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_g502_lightspeed_info() {
        let mut payload = [0; 16];
        payload[..11].copy_from_slice(&[1, 3, 1, 5, 1, 0x0b, 0x10, 0x00, 0xff, 0x0a, 0x04]);
        let info = info_from_payload(&payload);
        assert_eq!(info.profile_format, 3);
        assert_eq!(info.profile_count, 5);
        assert_eq!(info.button_count, 11);
        assert_eq!(info.sector_size, 255);
    }

    #[test]
    fn decodes_directory_until_terminator() {
        let bytes = [
            0x00, 0x01, 0x01, 0xff, 0x00, 0x02, 0x00, 0xff, 0x00, 0x05, 0x01, 0xff, 0xff, 0xff,
            0xff, 0xff, 0x00, 0x03, 0x01, 0xff,
        ];
        let entries = directory_from_bytes(&bytes, 5);
        assert_eq!(
            entries,
            [
                ProfileEntry {
                    index: nz(1),
                    sector: 1,
                    enabled: true
                },
                ProfileEntry {
                    index: nz(2),
                    sector: 2,
                    enabled: false
                },
                ProfileEntry {
                    index: nz(5),
                    sector: 5,
                    enabled: true
                },
            ]
        );
    }

    fn nz(index: u8) -> NonZeroU8 {
        NonZeroU8::new(index).unwrap()
    }

    #[test]
    fn blank_directory_is_empty() {
        assert!(directory_from_bytes(&[0xff; 16], 5).is_empty());
    }

    #[test]
    fn rom_directory_entries_keep_their_low_byte_index() {
        let entries = directory_from_bytes(&[0x01, 0x01, 0x01, 0xff, 0xff, 0xff, 0, 0], 2);
        assert_eq!(entries[0].index, nz(1));
        assert_eq!(entries[0].sector, 0x0101);
    }

    #[test]
    fn decodes_utf16_names_and_drops_the_placeholder() {
        let encode = |s: &str| {
            let mut bytes: Vec<u8> = s.encode_utf16().flat_map(u16::to_le_bytes).collect();
            bytes.resize(NAME_LEN, 0xff);
            bytes
        };
        assert_eq!(name_from_bytes(&encode("Stock")), Some("Stock".into()));
        assert_eq!(name_from_bytes(&encode(UNNAMED_PLACEHOLDER)), None);
        assert_eq!(name_from_bytes(&[0xff; NAME_LEN]), None);
    }
}

/// Legacy G604 profile mode uses the same HID++ wire enum.
pub type ProfileMode = OnboardMode;

fn payload(bytes: &[u8]) -> [u8; 16] {
    let mut payload = [0; 16];
    payload[..bytes.len()].copy_from_slice(bytes);
    payload
}

/// Format-checked G604 flash geometry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OnboardDescriptor {
    /// Number of writable profiles.
    pub profiles: u8,
    /// Number of button slots per profile.
    pub buttons: u8,
    /// Number of writable sectors, including the directory sector.
    pub sectors: u8,
    /// Exact sector length, including its final two CRC bytes.
    pub sector_size: u16,
}
impl OnboardDescriptor {
    /// Accept only the known memory/profile format used by this G604.
    pub fn decode(payload: [u8; 16]) -> Result<Self, Hidpp20Error> {
        let sector_size = u16::from_be_bytes([payload[7], payload[8]]);
        if payload[0] != 1
            || payload[1] != 3
            || payload[5] != 16
            || payload[3] < 2
            || payload[6] < 3
            || !(255..=512).contains(&sector_size)
        {
            return Err(Hidpp20Error::UnsupportedResponse);
        }
        Ok(Self {
            profiles: payload[3],
            buttons: payload[5],
            sectors: payload[6],
            sector_size,
        })
    }
}
impl OnboardProfilesFeature {
    /// Original descriptor bytes, retained in the recovery journal.
    pub async fn raw_descriptor(&self) -> Result<[u8; 16], Hidpp20Error> {
        Ok(self.endpoint.call(0, [0; 3]).await?.extend_payload())
    }
    /// Read and validate memory geometry.
    pub async fn descriptor(&self) -> Result<OnboardDescriptor, Hidpp20Error> {
        OnboardDescriptor::decode(self.raw_descriptor().await?)
    }
    /// Read the current host/onboard mode.
    pub async fn mode(&self) -> Result<ProfileMode, Hidpp20Error> {
        ProfileMode::try_from(self.endpoint.call(2, [0; 3]).await?.extend_payload()[0])
            .map_err(|_| Hidpp20Error::UnsupportedResponse)
    }
    /// Select an execution mode, then verify its read-back.
    pub async fn select_mode(&self, mode: ProfileMode) -> Result<(), Hidpp20Error> {
        self.endpoint
            .call_long_write_through(1, payload(&[mode as u8]))
            .await?;
        if self.mode().await? != mode {
            return Err(Hidpp20Error::UnsupportedResponse);
        }
        Ok(())
    }
    /// Read the active profile sector.
    pub async fn profile(&self) -> Result<u16, Hidpp20Error> {
        let p = self.endpoint.call(4, [0; 3]).await?.extend_payload();
        Ok(u16::from_be_bytes([p[0], p[1]]))
    }
    /// Select an onboard profile and verify it.
    pub async fn select_profile(&self, sector: u16) -> Result<(), Hidpp20Error> {
        self.endpoint
            .call_long_write_through(3, payload(&sector.to_be_bytes()))
            .await?;
        if self.profile().await? != sector {
            return Err(Hidpp20Error::UnsupportedResponse);
        }
        Ok(())
    }
    /// Read the exact sector size, overlapping the final 16-byte request.
    pub async fn read_sector(&self, sector: u16, size: u16) -> Result<Vec<u8>, Hidpp20Error> {
        if !(16..=512).contains(&size) {
            return Err(Hidpp20Error::UnsupportedResponse);
        }
        let mut result = Vec::with_capacity(usize::from(size));
        let mut offset = 0u16;
        while offset + 16 <= size {
            let chunk = self.read_chunk(sector, offset).await?;
            result.extend_from_slice(&chunk);
            offset += 16;
        }
        if offset < size {
            let chunk = self.read_chunk(sector, size - 16).await?;
            result.extend_from_slice(&chunk[usize::from(offset - (size - 16))..]);
        }
        Ok(result)
    }
    async fn read_chunk(&self, sector: u16, offset: u16) -> Result<[u8; 16], Hidpp20Error> {
        let [a, b] = sector.to_be_bytes();
        let [c, d] = offset.to_be_bytes();
        Ok(self
            .endpoint
            .call_long(5, payload(&[a, b, c, d]))
            .await?
            .extend_payload())
    }
    /// Write exactly one CRC-valid sector and compare every byte after commit.
    /// The caller must preserve an original backup before entering this operation.
    pub async fn write_sector(&self, sector: u16, bytes: &[u8]) -> Result<(), Hidpp20Error> {
        if !(16..=512).contains(&bytes.len()) || !valid_crc(bytes) {
            return Err(Hidpp20Error::UnsupportedResponse);
        }
        let size = u16::try_from(bytes.len()).map_err(|_| Hidpp20Error::UnsupportedResponse)?;
        let [a, b] = sector.to_be_bytes();
        let [c, d] = size.to_be_bytes();
        self.endpoint
            .call_long_write_through(6, payload(&[a, b, 0, 0, c, d]))
            .await?;
        for chunk in bytes.chunks(16) {
            self.endpoint
                .call_long_write_through(7, payload(chunk))
                .await?;
        }
        self.endpoint.call_long_write_through(8, [0; 16]).await?;
        if self.read_sector(sector, size).await? != bytes {
            return Err(Hidpp20Error::UnsupportedResponse);
        }
        Ok(())
    }
}

/// CRC-16/CCITT-FALSE, stored big-endian in the final two sector bytes.
#[must_use]
pub fn crc16(bytes: &[u8]) -> u16 {
    let mut crc = 0xffffu16;
    for byte in bytes {
        crc ^= u16::from(*byte) << 8;
        for _ in 0..8 {
            crc = if crc & 0x8000 != 0 {
                (crc << 1) ^ 0x1021
            } else {
                crc << 1
            };
        }
    }
    crc
}

/// Whether a complete sector has its expected trailing CRC.
#[must_use]
pub fn valid_crc(bytes: &[u8]) -> bool {
    bytes.len() >= 2 && crc16(&bytes[..bytes.len() - 2]).to_be_bytes() == bytes[bytes.len() - 2..]
}

/// Recompute the CRC after a local edit without rebuilding unknown fields.
pub fn update_crc(bytes: &mut [u8]) -> Result<(), Hidpp20Error> {
    let len = bytes.len();
    if len < 2 {
        return Err(Hidpp20Error::UnsupportedResponse);
    }
    let crc = crc16(&bytes[..len - 2]).to_be_bytes();
    bytes[len - 2..].copy_from_slice(&crc);
    Ok(())
}

#[cfg(test)]
mod g604_tests {
    use super::*;
    #[test]
    fn g604_geometry_and_crc_match_independent_values() {
        let descriptor =
            OnboardDescriptor::decode([1, 3, 1, 5, 1, 16, 16, 0, 255, 10, 4, 0, 0, 0, 0, 0])
                .unwrap();
        assert_eq!(descriptor.sector_size, 255);
        assert_eq!(crc16(b"123456789"), 0x29b1);
        let mut sector = vec![0xff; 255];
        update_crc(&mut sector).unwrap();
        assert_eq!(sector.len(), 255);
        assert!(valid_crc(&sector));
        sector[17] ^= 1;
        assert!(!valid_crc(&sector));
    }
    #[test]
    fn unknown_geometry_is_rejected() {
        OnboardDescriptor::decode([0; 16]).unwrap_err();
    }
}
