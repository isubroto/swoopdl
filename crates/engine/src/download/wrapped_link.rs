use base64::Engine as _;
use base64::alphabet;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
use url::{ParseError, Url};

const BASE64: GeneralPurpose = GeneralPurpose::new(
    &alphabet::STANDARD,
    GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent),
);

pub(super) enum Wrapper {
    Thunder,
    FlashGet,
    Qqdl,
}

impl Wrapper {
    pub(super) fn from_scheme(scheme: &str) -> Option<Self> {
        if scheme.eq_ignore_ascii_case("thunder") {
            Some(Self::Thunder)
        } else if scheme.eq_ignore_ascii_case("flashget") {
            Some(Self::FlashGet)
        } else if scheme.eq_ignore_ascii_case("qqdl") {
            Some(Self::Qqdl)
        } else {
            None
        }
    }

    pub(super) fn parse(self, payload: &str) -> Result<Url, ParseError> {
        let payload = payload.split('&').next().unwrap_or_default();
        // Some clients append a slash. Try the full payload first because '/' is also Base64.
        self.decode_url(payload)
            .or_else(|| self.decode_url(payload.strip_suffix('/')?))
            .ok_or(ParseError::RelativeUrlWithoutBase)
    }

    fn decode_url(&self, payload: &str) -> Option<Url> {
        let bytes = BASE64.decode(payload).ok()?;
        let decoded = encoding_rs::UTF_8
            .decode_without_bom_handling_and_without_replacement(&bytes)
            .or_else(|| {
                encoding_rs::GBK.decode_without_bom_handling_and_without_replacement(&bytes)
            })?;
        let text = match self {
            Self::Thunder => decoded.strip_prefix("AA")?.strip_suffix("ZZ")?,
            Self::FlashGet if let Some(text) = decoded.strip_prefix("[FLASHGET]") => text
                .strip_suffix("[FLASHGET]")
                .or_else(|| text.strip_suffix("[/FLASHGET]"))?,
            Self::FlashGet | Self::Qqdl => &decoded,
        };
        let url = super::parse_direct_url(text.trim()).ok()?;
        (super::supported(&url) || url.as_str().starts_with("magnet:?")).then_some(url)
    }
}
