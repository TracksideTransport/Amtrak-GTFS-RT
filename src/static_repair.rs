//! Repairs for upstream static defects that would otherwise reject Amtrak's whole schedule.
//!
//! The GTFS parser refuses a feed whose `stop_times.txt` names a stop that `stops.txt` does not
//! define (`The id OSM is not known`), and the standards validator reports the same rows as
//! `foreign_key_violation` errors. Amtrak has published such a feed: in 20261018 the Mardi Gras
//! Service calls at Ocean Springs (`OSM`) with no `OSM` row in `stops.txt`. Rather than reject
//! every later schedule, the service drops those stop times, which keeps each trip's other calls,
//! and logs which stops were missing. The transform is deterministic, so unchanged upstream bytes
//! still compare equal.
//!
//! A second repair corrects stops whose published location or timezone is provably wrong, from a
//! small checked-in table ([`STOP_CORRECTIONS`]). Each correction names the exact upstream value
//! it replaces and applies to that value only, so it stops applying on its own once Amtrak
//! publishes a different one. Only `stop_lat`, `stop_lon`, and `stop_timezone` are touched, never
//! an id. Neither repair changes `feed_info.txt`, so the static version is unaffected.

use crate::static_augment::{fail, read_entry, replace_entry, AugmentError, UTF8_BOM};
use std::collections::{BTreeMap, HashSet};

const STOPS_FILE: &str = "stops.txt";
const STOP_TIMES_FILE: &str = "stop_times.txt";

/// `upstream` without stop times whose stop is missing from `stops.txt`, or `None` when nothing
/// needs repair or the archive cannot be read (the parse that follows then reports why).
pub fn repair_static(upstream: &[u8]) -> Option<Vec<u8>> {
    let dropped = attempt(drop_dangling_stop_times(upstream));
    let after_drop = dropped.as_deref().unwrap_or(upstream);
    match attempt(correct_stops(after_drop, STOP_CORRECTIONS)) {
        Some(corrected) => Some(corrected),
        None => dropped,
    }
}

fn attempt(result: Result<Option<Vec<u8>>, AugmentError>) -> Option<Vec<u8>> {
    match result {
        Ok(repaired) => repaired,
        Err(error) => {
            tracing::warn!(%error, stage = "static", "static repair skipped");
            None
        }
    }
}

/// One stop field and the upstream value a correction replaces.
pub struct FieldFix {
    /// `stops.txt` column.
    pub column: &'static str,
    /// The wrong value Amtrak publishes. Anything else is left alone.
    pub from: &'static str,
    /// The corrected value.
    pub to: &'static str,
}

/// Corrections for one stop, with the evidence for them.
pub struct StopCorrection {
    /// `stop_id` the fixes apply to.
    pub stop_id: &'static str,
    /// Why the upstream values are wrong and where the new ones come from.
    pub reason: &'static str,
    /// Field replacements.
    pub fixes: &'static [FieldFix],
}

/// Known upstream location and timezone errors, as published in the 20261203 feed.
///
/// WMD (Williams), SAA (Sacramento) and OLD (Orland) are California Thruway stops whose
/// coordinates are in California but whose timezone says `America/New_York`. LBO (Los Banos, CA)
/// has coordinates in Manitoba, Canada, and the same Eastern timezone; Amtrak's station directory
/// lists it as Pacific. The LBO replacement is the OpenStreetMap geocode of 955 W Pacheco Blvd,
/// Los Banos, the stop address third-party schedule aggregators give; Amtrak publishes none, so it
/// is accurate to the block, not the curb.
pub const STOP_CORRECTIONS: &[StopCorrection] = &[
    StopCorrection {
        stop_id: "LBO",
        reason: "coordinates are in Manitoba; Los Banos is in California",
        fixes: &[
            FieldFix {
                column: "stop_lat",
                from: "54.77395978",
                to: "37.0566",
            },
            FieldFix {
                column: "stop_lon",
                from: "-101.84806319",
                to: "-120.8697",
            },
            FieldFix {
                column: "stop_timezone",
                from: "America/New_York",
                to: "America/Los_Angeles",
            },
        ],
    },
    StopCorrection {
        stop_id: "WMD",
        reason: "Williams, CA is in the Pacific timezone",
        fixes: &[FieldFix {
            column: "stop_timezone",
            from: "America/New_York",
            to: "America/Los_Angeles",
        }],
    },
    StopCorrection {
        stop_id: "SAA",
        reason: "Sacramento, CA is in the Pacific timezone",
        fixes: &[FieldFix {
            column: "stop_timezone",
            from: "America/New_York",
            to: "America/Los_Angeles",
        }],
    },
    StopCorrection {
        stop_id: "OLD",
        reason: "Orland, CA is in the Pacific timezone",
        fixes: &[FieldFix {
            column: "stop_timezone",
            from: "America/New_York",
            to: "America/Los_Angeles",
        }],
    },
];

/// `upstream` with `corrections` applied to `stops.txt`, or `None` when no field still holds the
/// wrong value.
fn correct_stops(
    upstream: &[u8],
    corrections: &[StopCorrection],
) -> Result<Option<Vec<u8>>, AugmentError> {
    let stops = read_entry(upstream, STOPS_FILE)?;
    let mut reader = csv_reader(&stops);
    let headers = reader
        .headers()
        .map_err(|error| fail("stops.txt header", error))?
        .clone();
    let id = column(&mut reader, STOPS_FILE, "stop_id")?;
    let mut rows = Vec::new();
    let mut changed = false;
    for record in reader.records() {
        let record = record.map_err(|error| fail("stops.txt row", error))?;
        let stop_id = record.get(id).unwrap_or_default().trim();
        let Some(correction) = corrections.iter().find(|c| c.stop_id == stop_id) else {
            rows.push(record);
            continue;
        };
        let mut fields: Vec<String> = record.iter().map(str::to_string).collect();
        for fix in correction.fixes {
            let Some(index) = headers
                .iter()
                .position(|header| header.trim() == fix.column)
            else {
                continue;
            };
            if fields.get(index).map(|value| value.trim()) == Some(fix.from) {
                fields[index] = fix.to.to_string();
                changed = true;
                tracing::warn!(
                    stop = stop_id,
                    column = fix.column,
                    from = fix.from,
                    to = fix.to,
                    reason = correction.reason,
                    stage = "static",
                    "stop field is wrong upstream; corrected"
                );
            }
        }
        rows.push(csv::StringRecord::from(fields));
    }
    if !changed {
        return Ok(None);
    }
    let mut writer = csv::WriterBuilder::new()
        .flexible(true)
        .terminator(csv::Terminator::Any(b'\n'))
        .from_writer(Vec::new());
    writer
        .write_record(&headers)
        .map_err(|error| fail("stops.txt write", error))?;
    for row in &rows {
        writer
            .write_record(row)
            .map_err(|error| fail("stops.txt write", error))?;
    }
    let body = writer
        .into_inner()
        .map_err(|error| fail("stops.txt write", error))?;
    let mut rewritten = Vec::new();
    if stops.starts_with(UTF8_BOM) {
        rewritten.extend_from_slice(UTF8_BOM);
    }
    rewritten.extend_from_slice(&body);
    replace_entry(upstream, STOPS_FILE, &rewritten).map(Some)
}

fn drop_dangling_stop_times(upstream: &[u8]) -> Result<Option<Vec<u8>>, AugmentError> {
    let stops = read_entry(upstream, STOPS_FILE)?;
    let mut reader = csv_reader(&stops);
    let id = column(&mut reader, STOPS_FILE, "stop_id")?;
    let mut known = HashSet::new();
    for record in reader.records() {
        let record = record.map_err(|error| fail("stops.txt row", error))?;
        known.insert(record.get(id).unwrap_or_default().trim().to_string());
    }

    let stop_times = read_entry(upstream, STOP_TIMES_FILE)?;
    let mut reader = csv_reader(&stop_times);
    let stop = column(&mut reader, STOP_TIMES_FILE, "stop_id")?;
    let headers = reader
        .headers()
        .map_err(|error| fail("stop_times.txt header", error))?
        .clone();
    let mut kept = Vec::new();
    let mut dropped: BTreeMap<String, usize> = BTreeMap::new();
    for record in reader.records() {
        let record = record.map_err(|error| fail("stop_times.txt row", error))?;
        let stop_id = record.get(stop).unwrap_or_default().trim();
        if known.contains(stop_id) {
            kept.push(record);
        } else {
            *dropped.entry(stop_id.to_string()).or_default() += 1;
        }
    }
    if dropped.is_empty() {
        return Ok(None);
    }
    for (stop_id, rows) in &dropped {
        tracing::warn!(
            stop = stop_id.as_str(),
            rows,
            stage = "static",
            "stop times name a stop missing from stops.txt; dropped"
        );
    }

    let mut writer = csv::WriterBuilder::new()
        .flexible(true)
        .terminator(csv::Terminator::Any(b'\n'))
        .from_writer(Vec::new());
    writer
        .write_record(&headers)
        .map_err(|error| fail("stop_times.txt write", error))?;
    for record in &kept {
        writer
            .write_record(record)
            .map_err(|error| fail("stop_times.txt write", error))?;
    }
    let rewritten = writer
        .into_inner()
        .map_err(|error| fail("stop_times.txt write", error))?;
    replace_entry(upstream, STOP_TIMES_FILE, &rewritten).map(Some)
}

fn csv_reader(raw: &[u8]) -> csv::Reader<&[u8]> {
    let body = raw.strip_prefix(UTF8_BOM).unwrap_or(raw);
    // Short rows omitting trailing empty fields are legal GTFS.
    csv::ReaderBuilder::new().flexible(true).from_reader(body)
}

fn column(reader: &mut csv::Reader<&[u8]>, file: &str, name: &str) -> Result<usize, AugmentError> {
    reader
        .headers()
        .map_err(|error| fail(file, error))?
        .iter()
        .position(|header| header.trim() == name)
        .ok_or_else(|| AugmentError(format!("{file} has no {name}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::static_augment::{augment_static, PlatformTable};
    use gtfs_structures::Gtfs;
    use std::io::{Cursor, Write};
    use zip::write::SimpleFileOptions;
    use zip::ZipWriter;

    /// Amtrak's 20261018 shape: the Mardi Gras Service calls at `OSM`, which `stops.txt` omits.
    fn mardi_gras_zip(stop_times: &str) -> Vec<u8> {
        let mut archive = ZipWriter::new(Cursor::new(Vec::new()));
        let options = SimpleFileOptions::default();
        let files = [
            ("agency.txt", "agency_id,agency_name,agency_url,agency_timezone\n51,Amtrak,https://www.amtrak.com,America/New_York\n"),
            ("stops.txt", "stop_id,stop_code,stop_name,stop_url,stop_timezone,stop_lat,stop_lon\r\n\
BIX,BIX,Biloxi Amtrak Station,https://www.amtrak.com/stations/bix,America/Chicago,30.398,-88.892\r\n\
NHV,NHV,New Haven Union Station,https://www.amtrak.com/stations/nhv,America/New_York,41.297,-72.926\r\n\
PAG,PAG,Pascagoula Amtrak Station,https://www.amtrak.com/stations/pag,America/Chicago,30.367,-88.556\r\n"),
            ("routes.txt", "route_id,agency_id,route_short_name,route_long_name,route_type\n42996,51,,Mardi Gras Service,2\n"),
            ("trips.txt", "route_id,service_id,trip_id,trip_short_name,direction_id,shape_id,trip_headsign\n42996,svc,312328,26,1,,Mobile Amtrak Sta\n"),
            ("stop_times.txt", stop_times),
            ("calendar_dates.txt", "service_id,date,exception_type\nsvc,20261019,1\n"),
            ("feed_info.txt", "feed_publisher_name,feed_publisher_url,feed_lang,feed_version\nAmtrak,http://www.amtrak.com,en,20261018\n"),
        ];
        for (name, contents) in files {
            archive.start_file(name, options).unwrap();
            archive.write_all(contents.as_bytes()).unwrap();
        }
        archive.finish().unwrap().into_inner()
    }

    const DANGLING: &str = "trip_id,arrival_time,departure_time,stop_id,stop_sequence,pickup_type,drop_off_type,timepoint\r\n\
312328,19:39:00,19:39:00,BIX,4,0,0,1\r\n\
312328,19:47:00,19:52:00,OSM,5,0,0,1\r\n\
312328,20:11:00,20:11:00,PAG,6,0,0,1\r\n";

    #[test]
    fn stop_times_naming_a_missing_stop_are_dropped() {
        let upstream = mardi_gras_zip(DANGLING);
        let Err(error) = Gtfs::from_reader(Cursor::new(upstream.clone())) else {
            panic!("the fixture must reproduce the upstream parse failure");
        };
        assert_eq!(error.to_string(), "The id OSM is not known");

        let repaired = repair_static(&upstream).unwrap();
        let gtfs = Gtfs::from_reader(Cursor::new(repaired.clone())).unwrap();
        let calls: Vec<(&str, u32)> = gtfs.trips["312328"]
            .stop_times
            .iter()
            .map(|time| (time.stop.id.as_str(), time.stop_sequence))
            .collect();
        assert_eq!(calls, [("BIX", 4), ("PAG", 6)]);
        assert_eq!(repair_static(&upstream), Some(repaired.clone()));
        assert_eq!(
            read_entry(&repaired, STOPS_FILE),
            read_entry(&upstream, STOPS_FILE)
        );
    }

    fn zip_with_stops(stops: &str) -> Vec<u8> {
        let base = mardi_gras_zip(DANGLING);
        replace_entry(&base, STOPS_FILE, stops.as_bytes()).unwrap()
    }

    const BAD_STOPS: &str = "stop_id,stop_name,stop_timezone,stop_lat,stop_lon\n\
BIX,Biloxi,America/Chicago,30.398,-88.892\n\
LBO,Lbo,America/New_York,54.77395978,-101.84806319\n\
WMD,Wmd,America/New_York,39.157083,-122.146998\n\
NHV,New Haven,America/New_York,41.297,-72.926\n\
PAG,Pascagoula,America/Chicago,30.367,-88.556\n";

    fn stop_row(zip: &[u8], stop: &str) -> Vec<String> {
        let stops = read_entry(zip, STOPS_FILE).unwrap();
        let mut reader = csv_reader(&stops);
        let row = reader
            .records()
            .map(Result::unwrap)
            .find(|record| &record[0] == stop)
            .unwrap();
        row.iter().map(str::to_string).collect()
    }

    #[test]
    fn known_wrong_stop_fields_are_corrected() {
        let upstream = zip_with_stops(BAD_STOPS);
        let repaired = repair_static(&upstream).unwrap();
        assert_eq!(
            stop_row(&repaired, "LBO"),
            ["LBO", "Lbo", "America/Los_Angeles", "37.0566", "-120.8697"]
        );
        assert_eq!(
            stop_row(&repaired, "WMD"),
            [
                "WMD",
                "Wmd",
                "America/Los_Angeles",
                "39.157083",
                "-122.146998"
            ]
        );
        // Other stops, including an Eastern one, are untouched.
        for stop in ["BIX", "NHV", "PAG"] {
            assert_eq!(stop_row(&repaired, stop), stop_row(&upstream, stop));
        }
        assert_eq!(repair_static(&upstream), Some(repaired.clone()));
        // The repair of an already repaired feed is a no-op.
        assert_eq!(repair_static(&repaired), None);
        assert_eq!(
            read_entry(&repaired, "feed_info.txt"),
            read_entry(&upstream, "feed_info.txt")
        );
    }

    #[test]
    fn a_value_amtrak_has_fixed_is_not_overwritten() {
        let fixed = "stop_id,stop_name,stop_timezone,stop_lat,stop_lon\n\
LBO,Los Banos,America/Los_Angeles,37.06,-120.85\n\
WMD,Wmd,America/Los_Angeles,39.157083,-122.146998\n";
        assert_eq!(
            correct_stops(&zip_with_stops(fixed), STOP_CORRECTIONS).unwrap(),
            None
        );
        // A new wrong coordinate Amtrak publishes later is not ours to replace either.
        let moved = "stop_id,stop_name,stop_timezone,stop_lat,stop_lon\n\
LBO,Lbo,America/New_York,55.0,-101.0\n";
        let repaired = correct_stops(&zip_with_stops(moved), STOP_CORRECTIONS)
            .unwrap()
            .unwrap();
        assert_eq!(
            stop_row(&repaired, "LBO"),
            ["LBO", "Lbo", "America/Los_Angeles", "55.0", "-101.0"]
        );
    }

    #[test]
    fn stop_corrections_keep_the_bom_and_parse() {
        let mut stops = UTF8_BOM.to_vec();
        stops.extend_from_slice(BAD_STOPS.as_bytes());
        let upstream = replace_entry(&mardi_gras_zip(DANGLING), STOPS_FILE, &stops).unwrap();
        let repaired = repair_static(&upstream).unwrap();
        assert!(read_entry(&repaired, STOPS_FILE)
            .unwrap()
            .starts_with(UTF8_BOM));
        let gtfs = Gtfs::from_reader(Cursor::new(repaired)).unwrap();
        assert_eq!(
            gtfs.stops["LBO"].timezone.as_deref(),
            Some("America/Los_Angeles")
        );
        assert_eq!(gtfs.stops["LBO"].latitude, Some(37.0566));
    }

    #[test]
    fn corrections_cover_only_stops_that_exist_upstream_wrong() {
        // Every correction must change something on the feed it was written for.
        for correction in STOP_CORRECTIONS {
            assert!(!correction.fixes.is_empty(), "{}", correction.stop_id);
            for fix in correction.fixes {
                assert_ne!(fix.from, fix.to, "{} {}", correction.stop_id, fix.column);
            }
        }
    }

    #[test]
    fn a_repaired_feed_takes_platform_stops() {
        let repaired = repair_static(&mardi_gras_zip(DANGLING)).unwrap();
        let table = PlatformTable::parse("NHV=1").unwrap();
        let gtfs = Gtfs::from_reader(Cursor::new(
            augment_static(&repaired, &table, None).unwrap(),
        ))
        .unwrap();
        assert!(gtfs.stops.contains_key("NHV:track:1"));
    }

    #[test]
    fn a_consistent_feed_is_left_alone() {
        let upstream = mardi_gras_zip(
            "trip_id,arrival_time,departure_time,stop_id,stop_sequence\n\
312328,19:39:00,19:39:00,BIX,4\n312328,20:11:00,20:11:00, PAG ,6\n",
        );
        assert_eq!(repair_static(&upstream), None);
        assert_eq!(repair_static(b"not a zip"), None);
    }
}
