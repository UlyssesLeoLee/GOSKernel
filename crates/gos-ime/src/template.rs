//! Code templates: `(language)-[offers {weight}]->(template)`, chosen by the
//! file's extension and what stands before the caret.

use alloc::vec::Vec;

static DATA: &str = include_str!("../data/templates.tsv");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Template {
    pub trigger: &'static str,
    pub label: &'static str,
    weight: u32,
    /// `\n` (two characters) for line breaks, `$0` for the caret.
    pub text: &'static str,
}

/// Templates for files with this extension whose trigger starts with `typed`,
/// exact triggers first, then the heaviest.  Nothing for an empty `typed`.
pub fn templates(extension: &str, typed: &str) -> Vec<Template> {
    if typed.is_empty() {
        return Vec::new();
    }
    let mut out: Vec<Template> = DATA
        .lines()
        .filter_map(|line| {
            let mut fields = line.split('\t');
            let languages = fields.next()?;
            let trigger = fields.next()?;
            let weight = fields.next()?.parse().ok()?;
            let (label, text) = (fields.next()?, fields.next()?);
            let offered = languages.split(',').any(|e| e == extension) && trigger.starts_with(typed);
            offered.then_some(Template { trigger, label, weight, text })
        })
        .collect();
    out.sort_by_key(|t| (t.trigger != typed, core::cmp::Reverse(t.weight)));
    out
}
