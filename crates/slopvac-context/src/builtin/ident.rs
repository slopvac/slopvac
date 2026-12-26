//! The `public-identifier` tagger: the identifier of a public standard, advisory or proposal,
//! such as `RFC 9110`, `CVE-2024-3094` or `ECMA-262`.
//!
//! The shapes are a closed list. A shape with more structure than one prefix and one number
//! (two numeric segments, a colon year, a dotted number, a letter after the number, a fixed
//! alphabet) needs no vocabulary. The single-segment `BODY-n` form has the same shape as a
//! tracker key such as `PROJ-262`, so only a listed body name marks it. The list names bodies
//! and never numbers, so `ECMA-\d+` covers every Ecma standard. A tracker key, `GH-12`,
//! `AB#123`, a pull request number and a document's own short ids such as `TM-12` match no
//! shape.
//!
//! Each tag spans the identifier only, not its sentence, so a rule that skips the tag still
//! reports in the prose around it. A tag's span is a source range: the engine maps the block
//! text through its projection.

use std::ops::Range;

use crate::messages::ContextMessage;
use crate::{BlockKind, DocumentView, Error, Pattern, Tag, TagSink, Tagger};

/// The tag this tagger sets, and its id.
pub const PUBLIC_IDENTIFIER: &str = "public-identifier";

/// The bodies whose name marks a `BODY-n` identifier as a standard: standards bodies, security
/// catalogues, ecosystem proposals, Unicode and identifier schemes, SPDX licence prefixes and
/// technical names such as `UTF-8` and `SHA-256`. Each entry is a PCRE2 fragment.
const BODIES: &[&str] = &[
    // Standards bodies.
    "RFC", "BCP", "STD", "FYI", "ECMA", "ISO", "IEC", "IEEE", "ITU", "ETSI", "ANSI", "INCITS",
    "ASTM", "DIN", "EN", "BS", "JIS", "NFPA", "ARINC", "DO", "SAE", "FIPS", "NIST", "SP", "OASIS",
    "IETF", "W3C", "WCAG", "MIL-STD", // Security catalogues.
    "CVE", "CWE", "CAPEC", r"MS\d{2}", "KB", "CIS", "OWASP", "ASVS",
    // Ecosystem proposals.
    "PEP", "JEP", "JSR", "KEP", "PSR", "SRFI", "TIP", "EIP", "ERC", "BIP", "NIP", "SIP", "CIP",
    "ZIP", "SLIP", "XEP", // Unicode and identifier schemes.
    "UAX", "UTS", "UTR", "ICD", "ISBN", "ISSN", "MPEG", "DVB", "NFC",
    // SPDX licence prefixes.
    "BSD", "GPL", "LGPL", "AGPL", "MPL", "EPL", "CC",
    // Technical names with the key shape.
    "UTF", "UCS", "SHA", "AES", "RSA", "MD", "CRC", "BLAKE", "ECDSA", "TLS", "SSL", "HTTP", "IPV",
    "GPU", "GPT",
];

/// The structural shapes, by name, each a PCRE2 pattern. They need no vocabulary.
const STRUCTURAL: &[(&str, &str)] = &[
    // Two or more numeric segments: `CVE-2024-3094`, `DSA-5555-1`, `RHSA-2024:1234`,
    // `RUSTSEC-2026-0649/0650`. A tracker key has one.
    (
        "multi-numeric",
        r"\b[A-Z][A-Z0-9]{1,11}-\d+(?:[-:./]\d+)+\b",
    ),
    // A GitHub advisory, from its fixed alphabet.
    ("ghsa", r"\bGHSA(?:-[23456789cfghjmpqrvwx]{4}){3}\b"),
    // An edition year after a colon: `ISO/IEC 27001:2022`, `A01:2021`.
    (
        "colon-year",
        r"\b[A-Z][\w/-]*[ -]?\d+(?:[-.]\d+)*:(?:19|20)\d{2}\b",
    ),
    // A dotted number: `TS 23.501`, `WCAG 2.2`, `T1059.001`.
    ("dotted", r"\b[A-Z][A-Z0-9]{0,9}[- ]?\d+(?:\.\d+)+\b"),
    // An ITU-T or ITU-R recommendation: `X.509`, `H.264`, `BT.709`.
    ("itu", r"\b[A-Z]{1,2}\.\d{2,4}(?:\.\d+)*\b"),
    // A letter after the number: `DO-178C`, `MIL-STD-810H`.
    (
        "number-letter",
        r"\b[A-Z][A-Z0-9]{1,9}-\d+[A-Za-z][A-Za-z0-9]*\b",
    ),
    // A WG21 paper: `P2300R10`, `N4950`.
    ("paper", r"\b(?:P|N)\d{4}(?:R\d+)?\b"),
    // A MITRE ATT&CK id: `T1059.001`, `TA0001`.
    ("attack", r"\b(?:T[AS]?|M|G|S|DS|C)\d{4}(?:\.\d{3})?\b"),
    // A Unicode report or a CERT/CC note with a hash: `UAX #9`, `VU#123456`.
    ("hash-body", r"\b(?:UAX|UTS|UTR|VU) ?#\d+\b"),
];

/// The name of the body shape.
const BODY_SHAPE: &str = "body-prefix";

/// The body shape: a listed body, optional `/BODY` parts, a hyphen, a space or nothing, and a
/// number with optional further segments and a letter suffix: `RFC 9110`, `ECMA-262`,
/// `ISO/IEC 27001`, `PEP 8`, `SP 800-53r5`.
fn body_pattern() -> String {
    format!(
        r"(?<![\w/.-])(?:{})(?:/[A-Z]+)*[- ]?\d+(?:[-:./]\d+)*(?:[A-Za-z]+\d*)?\b",
        BODIES.join("|")
    )
}

/// Tags the identifiers of public standards, advisories and proposals.
pub struct PublicIdentifierTagger {
    shapes: Vec<(&'static str, Pattern)>,
}

impl PublicIdentifierTagger {
    /// Compile the shapes.
    ///
    /// # Errors
    /// A shape that does not compile; the crate's tests prevent that.
    pub fn new() -> Result<Self, Error> {
        let mut shapes = vec![(BODY_SHAPE, Pattern::new(&body_pattern())?)];
        for (name, source) in STRUCTURAL {
            shapes.push((*name, Pattern::new(source)?));
        }
        Ok(Self { shapes })
    }

    /// The names of the shapes, in the order they are tried.
    #[must_use]
    pub fn shape_names(&self) -> Vec<&'static str> {
        self.shapes.iter().map(|(name, _)| *name).collect()
    }

    /// The identifiers in `text`, as byte ranges in text order with the shape that found each.
    /// Ranges that overlap merge into one, which keeps the name of its first shape.
    ///
    /// # Errors
    /// A PCRE2 match error, such as a match limit.
    pub fn find(&self, text: &str) -> Result<Vec<(Range<usize>, &'static str)>, Error> {
        // Every shape holds a digit, so text with none holds no identifier.
        if !text.bytes().any(|b| b.is_ascii_digit()) {
            return Ok(Vec::new());
        }
        let mut found = Vec::new();
        for (name, shape) in &self.shapes {
            found.extend(shape.find_all(text)?.into_iter().map(|r| (r, *name)));
        }
        found.sort_by_key(|(r, _)| (r.start, std::cmp::Reverse(r.end)));
        let mut merged: Vec<(Range<usize>, &'static str)> = Vec::with_capacity(found.len());
        for (range, name) in found {
            match merged.last_mut() {
                Some((last, _)) if range.start < last.end => last.end = last.end.max(range.end),
                _ => merged.push((range, name)),
            }
        }
        Ok(merged)
    }
}

impl Tagger for PublicIdentifierTagger {
    fn id(&self) -> &'static str {
        PUBLIC_IDENTIFIER
    }

    fn emitted_tags(&self) -> Vec<&str> {
        vec![PUBLIC_IDENTIFIER]
    }

    fn tag(&self, doc: &dyn DocumentView) -> Result<Vec<Tag>, Error> {
        let mut sink = TagSink::unbounded();
        self.tag_into(doc, &mut sink)?;
        Ok(sink.into_tags())
    }

    fn tag_into(&self, doc: &dyn DocumentView, sink: &mut TagSink) -> Result<(), Error> {
        for block in doc.blocks() {
            if block.kind == BlockKind::CodeBlock {
                continue;
            }
            for (range, shape) in self.find(block.text)? {
                // A range the host cannot place in the source gets no tag.
                let Some(span) = doc.text_span(&block, range) else {
                    continue;
                };
                sink.push_with(|| Tag {
                    kind: PUBLIC_IDENTIFIER.to_string(),
                    span,
                    confidence: 1.0,
                    evidence: ContextMessage::EvidencePublicIdentifier {
                        shape: shape.to_string(),
                    }
                    .to_string()
                    .into(),
                })?;
            }
        }
        Ok(())
    }
}
