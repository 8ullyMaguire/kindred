//! Soft floors: a tag the reader wants ranked *away*, not hidden.
//!
//! The shape is suki's (M152): a weight per name, applied to the score, so the work stays
//! reachable and loses position instead of disappearing. A hard filter makes a policy decision
//! on the reader's behalf and is invisible in the answer; a floor is a number in the answer.
//!
//! Three properties are load-bearing:
//!
//!   * **Multiplicative, never subtractive.** `score *= 1 - Σw` keeps the result in [0, 1] and
//!     preserves the order *among* floored works: a work that was twice as good as another
//!     floored work still is. It does move floored works below unfloored ones — that is the
//!     product, not a side effect — and it cannot send a score negative the way subtracting a
//!     constant can.
//!   * **Capped.** One floor may take at most `MAX_FLOOR` of a score and all of them together at
//!     most `MAX_FLOOR_TOTAL`, so "rank down" cannot silently become "filter out": the worst a
//!     work can lose is 60 % of its score.
//!   * **Reported.** A floor that matches nothing says so rather than looking applied. A typo is
//!     the common failure here and it must be visible in the response, not inferred from a list
//!     that did not move.
//!
//! The names are AO3 tag names, matched case-insensitively against the tags the candidate
//! carries. `floors` are data: they come from the instance's config, from `&floor=` on a
//! request, or both, and none of that needs a rebuild.

use crate::model::TagRef;

/// The most one floor may take from a score.
pub const MAX_FLOOR: f64 = 0.50;
/// The most all floors together may take. Above this a floor stops being a lean.
pub const MAX_FLOOR_TOTAL: f64 = 0.60;

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct SoftFloor {
    /// The tag name as the reader wrote it; matching is case-insensitive.
    pub name: String,
    /// How much of the score a matching work loses, 0..=MAX_FLOOR.
    pub weight: f64,
}

impl SoftFloor {
    pub fn matches(&self, tags: &[TagRef]) -> bool {
        let want = self.name.trim().to_lowercase();
        !want.is_empty()
            && tags
                .iter()
                .any(|t| t.name.trim().to_lowercase() == want)
    }
}

/// `"gore=0.15"` -> one floor. `=` or `:` may separate, because a URL query uses `=` and a
/// config line reads better with it too, but a colon survives being pasted into a shell.
pub fn parse_one(raw: &str) -> Result<SoftFloor, String> {
    let text = raw.trim();
    let (name, weight) = text
        .split_once('=')
        .or_else(|| text.split_once(':'))
        .ok_or_else(|| format!("floor {text:?} needs a weight, e.g. gore=0.15"))?;
    let name = name.trim();
    if name.is_empty() {
        return Err(format!("floor {text:?} names no tag"));
    }
    let weight: f64 = weight.trim().parse().map_err(|_| {
        format!(
            "floor {name:?} has weight {:?}, which is not a number",
            weight.trim()
        )
    })?;
    if !weight.is_finite() || !(0.0..=MAX_FLOOR).contains(&weight) {
        return Err(format!(
            "floor {name:?} is {weight}, outside 0..={MAX_FLOOR}; above the cap a floor stops \
             being a lean and becomes a filter, which is the thing this is not"
        ));
    }
    Ok(SoftFloor {
        name: name.to_string(),
        weight,
    })
}

/// `"gore=0.15,non-con=0.20"` -> two floors. Empty input is no floors.
pub fn parse_list(raw: &str) -> Result<Vec<SoftFloor>, String> {
    let mut out: Vec<SoftFloor> = Vec::new();
    for part in raw.split(',') {
        if part.trim().is_empty() {
            continue;
        }
        let f = parse_one(part)?;
        // The same name twice is a mistake worth naming: the second would silently win.
        if let Some(prev) = out.iter().find(|p| p.name.eq_ignore_ascii_case(&f.name)) {
            return Err(format!(
                "floor {:?} is given twice ({}, {}); keep one",
                f.name, prev.weight, f.weight
            ));
        }
        out.push(f);
    }
    let total: f64 = out.iter().map(|f| f.weight).sum();
    if total > MAX_FLOOR_TOTAL {
        return Err(format!(
            "floors add up to {total:.2}, above {MAX_FLOOR_TOTAL}; together they would hide works \
             rather than rank them down"
        ));
    }
    Ok(out)
}

/// What one candidate lost, and to which floors.
#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct Applied {
    /// The factor the score was multiplied by, 1.0 when nothing matched.
    pub factor: f64,
    /// The floors that matched this work, heaviest first.
    pub matched: Vec<String>,
}

impl Applied {
    pub fn is_empty(&self) -> bool {
        self.matched.is_empty()
    }
}

/// Apply the floors to one candidate's score, given its tag names.
///
/// The scoring loop holds tag *ids* (the mirror is id-based), so the caller resolves names and
/// passes them here rather than this module knowing about the index.
pub fn apply_names(floors: &[SoftFloor], names: &[String], score: f64) -> (f64, Applied) {
    if floors.is_empty() {
        return (score, Applied::default());
    }
    let mut matched: Vec<(&SoftFloor, f64)> = Vec::new();
    for f in floors {
        let want = f.name.trim();
        if !want.is_empty()
            && names
                .iter()
                .any(|n| n.trim().eq_ignore_ascii_case(want))
        {
            matched.push((f, f.weight));
        }
    }
    if matched.is_empty() {
        return (
            score,
            Applied {
                factor: 1.0,
                matched: Vec::new(),
            },
        );
    }
    matched.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    let taken: f64 = matched.iter().map(|(_, w)| *w).sum::<f64>().min(MAX_FLOOR_TOTAL);
    let factor = 1.0 - taken;
    (
        score * factor,
        Applied {
            factor,
            matched: matched.iter().map(|(f, _)| f.name.clone()).collect(),
        },
    )
}

/// The per-response report: what was asked for, what bit, and why not when it did not.
pub fn report(floors: &[SoftFloor], hits: usize, total: usize) -> serde_json::Value {
    if floors.is_empty() {
        return serde_json::json!({
            "applied": false,
            "reason": "no floor on this request",
        });
    }
    serde_json::json!({
        "applied": hits > 0,
        "requested": floors.iter().map(|f| serde_json::json!({
            "name": f.name,
            "weight": f.weight,
        })).collect::<Vec<_>>(),
        "hits": hits,
        "of": total,
        "reason": if hits == 0 {
            serde_json::json!("no candidate carried any of these tags; check the spelling")
        } else {
            serde_json::Value::Null
        },
    })
}

/// Convenience for callers that already hold typed tags (tests, and any surface that has them).
pub fn apply(floors: &[SoftFloor], tags: &[TagRef], score: f64) -> (f64, Applied) {
    let names: Vec<String> = tags.iter().map(|t| t.name.clone()).collect();
    apply_names(floors, &names, score)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tag(name: &str) -> TagRef {
        TagRef {
            id: 1,
            name: name.to_string(),
            kind: "freeform".to_string(),
        }
    }

    #[test]
    fn parses_weight_with_equals_or_colon() {
        assert_eq!(parse_one("gore=0.15").unwrap().weight, 0.15);
        assert_eq!(parse_one("gore:0.2").unwrap().weight, 0.2);
        assert_eq!(parse_one("  gore = 0.2 ").unwrap().name, "gore");
    }

    #[test]
    fn refuses_a_weight_above_the_cap() {
        let e = parse_one("gore=0.9").unwrap_err();
        assert!(e.contains("0.5"), "the error names the cap: {e}");
    }

    #[test]
    fn refuses_a_total_above_the_cap() {
        let e = parse_list("a=0.4,b=0.3").unwrap_err();
        assert!(e.contains("above 0.6"), "{e}");
    }

    #[test]
    fn refuses_the_same_floor_twice() {
        let e = parse_list("gore=0.1,Gore=0.2").unwrap_err();
        assert!(e.contains("twice"), "{e}");
    }

    #[test]
    fn a_floor_multiplies_and_keeps_the_order_of_floored_works() {
        let f = parse_list("gore=0.4").unwrap();
        let (s, a) = apply(&f, &[tag("Gore")], 1.0);
        assert!((s - 0.6).abs() < 1e-9, "{s}");
        assert_eq!(a.matched, vec!["gore".to_string()]);
        // Two floored works keep their distance: 0.9 vs 0.3 stays 0.54 vs 0.18.
        let (hi, _) = apply(&f, &[tag("Gore")], 0.9);
        let (lo, _) = apply(&f, &[tag("Gore")], 0.3);
        assert!(hi > lo);
        assert!((hi / lo - 3.0).abs() < 1e-9, "ratio preserved: {hi} / {lo}");
        // And a floored work can fall below an unfloored one — that is what ranking down means.
        let (floored, _) = apply(&f, &[tag("Gore")], 1.0);
        let (plain, _) = apply(&f, &[tag("fluff")], 0.7);
        assert!(floored < plain, "{floored} vs {plain}");
        // The cap holds when several floors match: 0.3 + 0.3 is allowed, the factor bottoms out
        // at 0.4, and nothing goes negative.
        let many = parse_list("gore=0.3,a=0.3").unwrap();
        let (capped, ap) = apply(&many, &[tag("gore"), tag("a")], 0.1);
        assert!((capped - 0.04).abs() < 1e-9, "{capped}");
        assert_eq!(ap.matched.len(), 2);
        // Ten floors cannot be asked for: the parser refuses a total above the cap.
        assert!(parse_list("a=0.3,b=0.3,c=0.3").is_err());
    }

    #[test]
    fn no_match_is_not_a_penalty() {
        let f = parse_list("gore=0.4").unwrap();
        let (s, a) = crate::floor::apply(&f, &[tag("fluff")], 0.9);
        assert!((s - 0.9).abs() < 1e-9);
        assert!(a.is_empty());
        let r = super::report(&f, 0, 10);
        assert_eq!(r["applied"], false);
        assert!(r["reason"].as_str().unwrap().contains("spelling"));
    }
}
