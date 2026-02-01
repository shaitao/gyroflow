// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright © 2022 Adrian <adrian.eddy at gmail>

pub fn update_file_times(output_url: &str, input_url: &str, additional_ms: Option<f64>) {
    if let Err(e) = || -> std::io::Result<()> {
        let input_path = gyroflow_core::filesystem::url_to_path(input_url);
        let output_path = gyroflow_core::filesystem::url_to_path(output_url);
        if input_path.is_empty() || output_path.is_empty() {
            return Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, format!("Can't get path from url! Input: {input_url} / {input_path}, output: {output_url} / {output_path}")));
        }
        let mut org_time_c = filetime_creation::FileTime::from_creation_time(&std::fs::metadata(&input_path)?);
        let mut org_time_m = filetime_creation::FileTime::from_last_modification_time(&std::fs::metadata(&input_path)?);
        if let Some(additional_ms) = additional_ms {
            if additional_ms > 0.0 {
                if let Some(ctime) = org_time_c {
                    org_time_c = Some(filetime_creation::FileTime::from_unix_time(ctime.unix_seconds() + (additional_ms / 1000.0).round() as i64, ctime.nanoseconds()));
                }
                org_time_m = filetime_creation::FileTime::from_unix_time(org_time_m.unix_seconds() + (additional_ms / 1000.0).round() as i64, org_time_m.nanoseconds());
            }
        }
        if cfg!(target_os = "windows") {
            if let Some(org_time_c) = org_time_c {
                ::log::debug!("Updating creation time of {} to {}", output_path, org_time_c.to_string());
                filetime_creation::set_file_ctime(output_path.clone(), org_time_c)?;
            }
        }
        ::log::debug!("Updating modification time of {} to {}", output_path, org_time_m.to_string());
        filetime_creation::set_file_mtime(output_path, org_time_m)?;

        Ok(())
    }() { ::log::warn!("Failed to update file times: {e:?}"); }
}

pub fn is_insta360(input_url: &str) -> bool {
    use std::io::*;
    let mut buf = vec![0u8; 32];
    let base = gyroflow_core::filesystem::get_engine_base();
    if let Ok(mut input) = gyroflow_core::filesystem::open_file(&base, input_url, false, false) {
        let _ = input.seek(SeekFrom::End(-32));
        let _ = input.read_exact(&mut buf);
    }
    &buf == b"8db42d694ccc418790edff439fe026bf"
}

pub fn copy_insta360_metadata(output_url: &str, input_url: &str) -> Result<(), gyroflow_core::filesystem::FilesystemError> {
    use std::io::*;
    pub const HEADER_SIZE: usize = 32 + 4 + 4 + 32; // padding(32), size(4), version(4), magic(32)
    pub const MAGIC: &[u8] = b"8db42d694ccc418790edff439fe026bf";

    let base = gyroflow_core::filesystem::get_engine_base();
    let mut input = gyroflow_core::filesystem::open_file(&base, input_url, false, false)?;

    let mut buf = vec![0u8; HEADER_SIZE];
    input.seek(SeekFrom::End(-(HEADER_SIZE as i64)))?;
    input.read_exact(&mut buf)?;
    if &buf[HEADER_SIZE-32..] == MAGIC {
        let extra_size = u32::from_le_bytes(buf[32..36].try_into().unwrap()) as i64;
        input.seek(SeekFrom::End(-extra_size))?;

        let mut output = gyroflow_core::filesystem::open_file(&base, output_url, true, false)?;
        output.seek(SeekFrom::End(0))?;
        std::io::copy(&mut input, &mut output.get_file())?;
    }

    Ok(())
}

pub fn report_lens_profile_usage(checksum: Option<String>) {
    if let Some(checksum) = checksum {
        if !checksum.is_empty() {
            gyroflow_core::run_threaded(move || {
                let url = format!("https://api.gyroflow.xyz/usage?checksum={checksum}");
                if let Ok(body) = ureq::get(url).call() {
                    ::log::debug!("Lens profile usage stats: {:?}", body.into_body().read_to_string());
                }
            });
        }
    }
}
