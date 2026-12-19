//! Static location projection and bounded RFC 5870 parsing; never performs map/network work.
//!
//! Decimal strings preserve exact boundary checks and stable descriptor equality without
//! rounding a location beyond a pole back onto it. Only validated numeric components reach
//! the fixed map destination. See https://www.rfc-editor.org/rfc/rfc5870#section-3.3.
use std::fmt;

use matrix_sdk::ruma::events::room::message::{LocationMessageEventContent, MessageType};

use crate::message::MessageEvent;

pub const MAX_GEO_URI_BYTES: usize = 2048;
const MAX_PARAMETERS: usize = 32;
const MAX_PARAMETER_NAME_BYTES: usize = 64;
const MAX_PARAMETER_VALUE_BYTES: usize = 256;
const MAX_DESCRIPTION_CHARS: usize = 128;
const MAX_DESCRIPTION_SCAN_CHARS: usize = 1024;

#[derive(Clone, PartialEq, Eq)]
pub struct LocationAttachment {
    pub description: String,
    pub status: LocationStatus,
}

impl fmt::Debug for LocationAttachment {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("LocationAttachment")
            .field("status", &self.status)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, PartialEq, Eq)]
pub enum LocationStatus {
    Valid(GeoLocation),
    Invalid,
    UnsupportedCrs,
}

impl fmt::Debug for LocationStatus {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Valid(_) => "Valid([location])",
            Self::Invalid => "Invalid",
            Self::UnsupportedCrs => "UnsupportedCrs",
        })
    }
}

impl LocationStatus {
    pub fn location(&self) -> Option<&GeoLocation> {
        match self {
            Self::Valid(location) => Some(location),
            Self::Invalid | Self::UnsupportedCrs => None,
        }
    }

    pub fn unavailable_reason(&self) -> Option<&'static str> {
        match self {
            Self::Valid(_) => None,
            Self::Invalid => Some("This location has invalid coordinates."),
            Self::UnsupportedCrs => Some("This location uses an unsupported coordinate system."),
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct GeoLocation {
    latitude: String,
    longitude: String,
    altitude: Option<String>,
    uncertainty: Option<String>,
    geo_uri: String,
}

impl fmt::Debug for GeoLocation {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("GeoLocation([location])")
    }
}

impl GeoLocation {
    pub fn latitude(&self) -> &str {
        &self.latitude
    }

    pub fn longitude(&self) -> &str {
        &self.longitude
    }

    pub fn altitude(&self) -> Option<&str> {
        self.altitude.as_deref()
    }

    pub fn uncertainty(&self) -> Option<&str> {
        self.uncertainty.as_deref()
    }

    pub fn geo_uri(&self) -> &str {
        &self.geo_uri
    }

    pub fn coordinates(&self) -> String {
        match &self.altitude {
            Some(altitude) => format!("{}, {}, {altitude}", self.latitude, self.longitude),
            None => format!("{}, {}", self.latitude, self.longitude),
        }
    }

    /// Caller opens this only after an explicit Open in OpenStreetMap action.
    pub fn map_url(&self) -> String {
        format!(
            "https://www.openstreetmap.org/?mlat={}&mlon={}#map=16/{}/{}",
            self.latitude, self.longitude, self.latitude, self.longitude
        )
    }
}

pub fn attachment(event: &MessageEvent) -> Option<LocationAttachment> {
    let MessageType::Location(content) = event.msgtype()? else {
        return None;
    };
    Some(from_content(content))
}

pub fn from_content(content: &LocationMessageEventContent) -> LocationAttachment {
    LocationAttachment {
        // Typed accessors preserve the enabled MSC3488 precedence. Never scan body links
        // or salvage fields from a failed Ruma deserialization.
        description: bounded_description(content.plain_text_representation()),
        status: parse_geo_uri(content.geo_uri()),
    }
}

fn bounded_description(value: &str) -> String {
    let mut result = String::new();
    let mut retained = 0;
    for character in value.chars().take(MAX_DESCRIPTION_SCAN_CHARS) {
        let character = match character {
            '\n' | '\r' | '\t' | '\u{2028}' | '\u{2029}' => ' ',
            character
                if character.is_control() ||
                    matches!(character, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}') =>
            {
                continue;
            },
            character => character,
        };
        if retained == MAX_DESCRIPTION_CHARS {
            break;
        }
        result.push(character);
        retained += 1;
    }
    result
}

/// Bounded syntax/CRS validation. Invalid inputs are never retained as actionable URLs.
pub fn parse_geo_uri(value: &str) -> LocationStatus {
    parse(value).unwrap_or(LocationStatus::Invalid)
}

fn parse(value: &str) -> Option<LocationStatus> {
    if value.len() > MAX_GEO_URI_BYTES ||
        !value.is_ascii() ||
        value.bytes().any(|byte| {
            byte.is_ascii_whitespace() || byte.is_ascii_control() || matches!(byte, b'?' | b'#')
        })
    {
        return None;
    }
    let (scheme, path) = value.split_once(':')?;
    if !scheme.eq_ignore_ascii_case("geo") {
        return None;
    }
    let mut parts = path.split(';');
    let raw_coordinates: Vec<_> = parts.next()?.split(',').collect();
    if !(2..=3).contains(&raw_coordinates.len()) {
        return None;
    }
    let coordinates: Vec<_> = raw_coordinates
        .iter()
        .map(|value| decimal(value, true))
        .collect::<Option<_>>()?;
    let mut crs_seen = false;
    let mut unsupported_crs = false;
    let mut uncertainty = None;
    let mut extensions = Vec::new();
    for (index, parameter) in parts.enumerate() {
        if index == MAX_PARAMETERS {
            return None;
        }
        let (name, value) = match parameter.split_once('=') {
            Some((name, value)) => (name, Some(value)),
            None => (parameter, None),
        };
        if !label(name) {
            return None;
        }
        let name = name.to_ascii_lowercase();
        match name.as_str() {
            "crs" => {
                if crs_seen || uncertainty.is_some() || !extensions.is_empty() {
                    return None;
                }
                let value = value?;
                if !label(value) {
                    return None;
                }
                crs_seen = true;
                unsupported_crs = !value.eq_ignore_ascii_case("wgs84");
            },
            "u" => {
                if uncertainty.is_some() || !extensions.is_empty() {
                    return None;
                }
                uncertainty = Some(decimal(value?, false)?);
            },
            _ => {
                let value = value.map(extension_value).transpose().ok()?;
                extensions.push((name, value));
            },
        }
    }
    if !coordinates.iter().all(|value| finite(value)) ||
        !uncertainty.as_ref().is_none_or(|value| finite(value))
    {
        return None;
    }
    // Future CRSes can have different coordinate ranges. Never reinterpret their
    // otherwise valid numeric payload as WGS84 or forward it to a map service.
    if unsupported_crs {
        return Some(LocationStatus::UnsupportedCrs);
    }
    if integer_digits(raw_coordinates[0]) > 2 ||
        integer_digits(raw_coordinates[1]) > 3 ||
        !in_range(&coordinates[0], "90") ||
        !in_range(&coordinates[1], "180")
    {
        return None;
    }
    let latitude = coordinates[0].clone();
    let longitude = coordinates[1].clone();
    let altitude = coordinates.get(2).cloned();
    let mut geo_uri = format!("geo:{latitude},{longitude}");
    if let Some(altitude) = &altitude {
        geo_uri.push(',');
        geo_uri.push_str(altitude);
    }
    if let Some(uncertainty) = &uncertainty {
        geo_uri.push_str(";u=");
        geo_uri.push_str(uncertainty);
    }
    for (name, value) in extensions {
        geo_uri.push(';');
        geo_uri.push_str(&name);
        if let Some(value) = value {
            geo_uri.push('=');
            geo_uri.push_str(&value);
        }
    }
    Some(LocationStatus::Valid(GeoLocation {
        latitude,
        longitude,
        altitude,
        uncertainty,
        geo_uri,
    }))
}

fn integer_digits(value: &str) -> usize {
    value.trim_start_matches('-').split('.').next().map_or(0, str::len)
}

fn finite(value: &str) -> bool {
    value.parse::<f64>().is_ok_and(f64::is_finite)
}

fn in_range(value: &str, limit: &str) -> bool {
    let magnitude = value.strip_prefix('-').unwrap_or(value);
    let (integer, fraction) = magnitude.split_once('.').unwrap_or((magnitude, ""));
    match integer.len().cmp(&limit.len()).then_with(|| integer.cmp(limit)) {
        std::cmp::Ordering::Less => true,
        std::cmp::Ordering::Equal => fraction.bytes().all(|byte| byte == b'0'),
        std::cmp::Ordering::Greater => false,
    }
}

fn decimal(value: &str, signed: bool) -> Option<String> {
    let negative = value.starts_with('-');
    if negative && !signed {
        return None;
    }
    let magnitude = if negative { &value[1..] } else { value };
    let (integer, fraction) = magnitude.split_once('.').unwrap_or((magnitude, ""));
    if integer.is_empty() ||
        !integer.bytes().all(|byte| byte.is_ascii_digit()) ||
        (magnitude.contains('.') && fraction.is_empty()) ||
        !fraction.bytes().all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    let integer = integer.trim_start_matches('0');
    let integer = if integer.is_empty() { "0" } else { integer };
    let fraction = fraction.trim_end_matches('0');
    let negative = negative && (integer != "0" || !fraction.is_empty());
    Some(format!(
        "{}{}{}{}",
        if negative { "-" } else { "" },
        integer,
        if fraction.is_empty() { "" } else { "." },
        fraction
    ))
}

fn label(value: &str) -> bool {
    !value.is_empty() &&
        value.len() <= MAX_PARAMETER_NAME_BYTES &&
        value.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
}

fn extension_value(value: &str) -> Result<String, ()> {
    if value.is_empty() || value.len() > MAX_PARAMETER_VALUE_BYTES {
        return Err(());
    }
    let bytes = value.as_bytes();
    let mut index = 0;
    let mut result = String::with_capacity(value.len());
    while index < bytes.len() {
        let byte = bytes[index];
        if byte == b'%' {
            let high = *bytes.get(index + 1).ok_or(())?;
            let low = *bytes.get(index + 2).ok_or(())?;
            if !high.is_ascii_hexdigit() || !low.is_ascii_hexdigit() {
                return Err(());
            }
            result.push('%');
            result.push(char::from(high.to_ascii_uppercase()));
            result.push(char::from(low.to_ascii_uppercase()));
            index += 3;
        } else if byte.is_ascii_alphanumeric() || b"-_.!~*'()[]:&+$".contains(&byte) {
            result.push(char::from(byte));
            index += 1;
        } else {
            return Err(());
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn content(body: &str, uri: &str) -> LocationMessageEventContent {
        serde_json::from_value(json!({"body":body,"geo_uri":uri})).unwrap()
    }

    fn valid(uri: &str) -> GeoLocation {
        match parse_geo_uri(uri) {
            LocationStatus::Valid(location) => location,
            status => panic!("Expected valid synthetic fixture {uri:?}, got {status:?}"),
        }
    }

    #[test]
    fn canonical_decimals_preserve_optional_altitude_and_uncertainty() {
        let location = valid("GEO:-00.000,001.2500,-02.500;CRS=WGS84;U=00.00");
        assert_eq!(location.latitude(), "0");
        assert_eq!(location.longitude(), "1.25");
        assert_eq!(location.altitude(), Some("-2.5"));
        assert_eq!(location.uncertainty(), Some("0"));
        assert_eq!(location.geo_uri(), "geo:0,1.25,-2.5;u=0");
        assert_eq!(location.coordinates(), "0, 1.25, -2.5");
        assert_ne!(valid("geo:0,0"), valid("geo:0,0,0"));
        assert_ne!(valid("geo:0,0"), valid("geo:0,0;u=0"));
    }

    #[test]
    fn exact_pole_and_antimeridian_boundaries_do_not_round_out_of_range_values() {
        for uri in ["geo:90,180", "geo:-90,-180", "geo:90,30", "geo:-0,-0"] {
            assert!(matches!(parse_geo_uri(uri), LocationStatus::Valid(_)), "{uri}");
        }
        for uri in [
            "geo:90.00000000000000001,0",
            "geo:-90.00000000000000001,0",
            "geo:0,180.00000000000000001",
            "geo:91,0",
            "geo:0,-181",
            "geo:090,0",
            "geo:0,0180",
        ] {
            assert_eq!(parse_geo_uri(uri), LocationStatus::Invalid, "{uri}");
        }
    }

    #[test]
    fn numeric_syntax_and_nonfinite_values_have_no_actionable_location() {
        for uri in [
            "geo:+1,2",
            "geo:.5,2",
            "geo:1.,2",
            "geo:1e1,2",
            "geo:NaN,2",
            "geo:Infinity,2",
            "geo:1,2,3,4",
            "geo:1,,2",
            "geo:%31,2",
            "geo:1,2;u=-0",
            "geo:1,2;u=+1",
            "geo:1,2;u=.5",
            "geo:1,2;u=1e3",
        ] {
            let status = parse_geo_uri(uri);
            assert_eq!(status, LocationStatus::Invalid, "{uri}");
            assert!(status.location().is_none());
        }
        assert_eq!(parse_geo_uri(&format!("geo:1,2,{}", "9".repeat(400))), LocationStatus::Invalid);
        assert_eq!(
            parse_geo_uri(&format!("geo:1,2;u={}", "9".repeat(400))),
            LocationStatus::Invalid
        );
    }

    #[test]
    fn reserved_parameters_have_single_values_and_rfc_order() {
        for uri in [
            "geo:1,2;crs",
            "geo:1,2;crs=",
            "geo:1,2;u",
            "geo:1,2;u=",
            "geo:1,2;crs=wgs84;CRS=wgs84",
            "geo:1,2;u=1;U=2",
            "geo:1,2;u=1;crs=wgs84",
            "geo:1,2;x;u=1",
            "geo:1,2;x;crs=wgs84",
            "geo:1,2;crs=wgs_84",
            "geo:1,2;crs=wgs84=extra",
        ] {
            assert_eq!(parse_geo_uri(uri), LocationStatus::Invalid, "{uri}");
        }
        assert_eq!(valid("geo:1,2;CRS=wGs84;U=3.50").geo_uri(), "geo:1,2;u=3.5");
    }

    #[test]
    fn unknown_crs_is_distinct_and_never_reinterpreted_as_wgs84() {
        let unsupported = parse_geo_uri("geo:1000,2000,3;crs=other-system;u=1");
        assert_eq!(unsupported, LocationStatus::UnsupportedCrs);
        assert!(unsupported.location().is_none());
        assert_eq!(
            unsupported.unavailable_reason(),
            Some("This location uses an unsupported coordinate system.")
        );
        assert_eq!(parse_geo_uri("geo:not-a-number,2;crs=other"), LocationStatus::Invalid);
        assert_eq!(
            parse_geo_uri(&format!("geo:1,2,{};crs=other", "9".repeat(400))),
            LocationStatus::Invalid
        );
    }

    #[test]
    fn optional_extensions_stay_in_copy_uri_and_never_reach_map_destination() {
        let location =
            valid("geo:12.5,8.50;crs=wgs84;u=3.5;NAME=%68%74%74%70%3a%2f%2fattacker.example;flag");
        assert_eq!(
            location.geo_uri(),
            "geo:12.5,8.5;u=3.5;name=%68%74%74%70%3A%2F%2Fattacker.example;flag"
        );
        assert_eq!(
            location.map_url(),
            "https://www.openstreetmap.org/?mlat=12.5&mlon=8.5#map=16/12.5/8.5"
        );
        assert!(!location.map_url().contains("attacker"));
        assert_eq!(valid("geo:1,2;x=a;x=b").geo_uri(), "geo:1,2;x=a;x=b");
        for uri in [
            "geo:1,2;x=",
            "geo:1,2;x=%",
            "geo:1,2;x=%GG",
            "geo:1,2;x=a=b",
            "geo:1,2;x_y=1",
        ] {
            assert_eq!(parse_geo_uri(uri), LocationStatus::Invalid, "{uri}");
        }
    }

    #[test]
    fn uri_and_extension_work_is_bounded() {
        assert_eq!(
            parse_geo_uri(&format!("geo:1,2;x={}", "a".repeat(MAX_GEO_URI_BYTES))),
            LocationStatus::Invalid
        );
        assert_eq!(
            parse_geo_uri(&format!("geo:1,2;{}=a", "a".repeat(MAX_PARAMETER_NAME_BYTES + 1))),
            LocationStatus::Invalid
        );
        assert_eq!(
            parse_geo_uri(&format!("geo:1,2;x={}", "a".repeat(MAX_PARAMETER_VALUE_BYTES + 1))),
            LocationStatus::Invalid
        );
        assert!(matches!(
            parse_geo_uri(&format!("geo:1,2{}", ";x".repeat(MAX_PARAMETERS))),
            LocationStatus::Valid(_)
        ));
        assert_eq!(
            parse_geo_uri(&format!("geo:1,2{}", ";x".repeat(MAX_PARAMETERS + 1))),
            LocationStatus::Invalid
        );
    }

    #[test]
    fn schemes_controls_queries_fragments_and_unicode_are_not_locations() {
        for uri in [
            "https://example.org/geo:1,2",
            "geo://1,2",
            " geo:1,2",
            "geo:1,2 ",
            "geo:1,2?z=4",
            "geo:1,2#map",
            "geo:1,2\n",
            "geo:1,2;x=é",
            "geo:1,2\0",
        ] {
            assert_eq!(parse_geo_uri(uri), LocationStatus::Invalid, "{uri:?}");
        }
    }

    #[test]
    fn typed_legacy_projection_has_safe_description_and_no_raw_debug_location() {
        let attachment =
            from_content(&content("Meeting\nplace\u{1b}\u{202e}", "geo:51.234,-0.12;u=10"));
        assert_eq!(attachment.description, "Meeting place");
        assert_eq!(attachment.status.location().unwrap().coordinates(), "51.234, -0.12");
        let debug = format!("{attachment:?} {:?}", attachment.status.location().unwrap());
        assert!(!debug.contains("51.234"));
        assert!(!debug.contains("Meeting"));
        let oversized = from_content(&content(&"é".repeat(10000), "geo:0,0"));
        assert_eq!(oversized.description.chars().count(), MAX_DESCRIPTION_CHARS);
        assert!(oversized.description.len() <= 512);
        let controls =
            from_content(&content(&format!("{}hidden tail", "\u{1b}".repeat(2000)), "geo:0,0"));
        assert!(controls.description.is_empty());
    }

    #[test]
    fn typed_msc3488_accessors_take_precedence_without_a_second_raw_parser() {
        let content: LocationMessageEventContent = serde_json::from_value(json!({
            "body":"Legacy description", "geo_uri":"geo:1,2",
            "org.matrix.msc1767.text":"Preferred description",
            "org.matrix.msc3488.location":{"uri":"geo:3,4","description":"Map label"}
        }))
        .unwrap();
        let attachment = from_content(&content);
        assert_eq!(attachment.description, "Preferred description");
        assert_eq!(attachment.status.location().unwrap().geo_uri(), "geo:3,4");
        assert!(
            serde_json::from_value::<LocationMessageEventContent>(
                json!({"body":"Missing required legacy shape"})
            )
            .is_err()
        );
    }

    #[test]
    fn accepted_message_type_drives_location_actions_not_body_links() {
        let event = |content| {
            MessageEvent::Original(Box::new(serde_json::from_value(json!({
            "type":"m.room.message", "room_id":"!room:example.org", "event_id":"$location",
            "sender":"@sender:example.org", "origin_server_ts":1700000000000u64,
            "content":content,
        })).unwrap()), Default::default())
        };
        let location =
            event(json!({"msgtype":"m.location","body":"Public landmark","geo_uri":"geo:1,2"}));
        assert_eq!(attachment(&location).unwrap().status.location().unwrap().geo_uri(), "geo:1,2");
        let text = event(json!({"msgtype":"m.text","body":"geo:1,2"}));
        assert!(attachment(&text).is_none());
    }
}
