//! The search query language, and the SQL it becomes.
//!
//! ## The grammar
//!
//! ```text
//! expr    := or
//! or      := and ( ('|' | 'OR') and )*
//! and     := not ( ('&' | 'AND')? not )*      -- juxtaposition is AND
//! not     := ('-' | '!' | 'NOT') not | primary
//! primary := '(' expr ')' | field '(' expr ')' | term
//! ```
//!
//! Precedence is `NOT` > `AND` > `OR`, as every query language a reader has met.
//! Parentheses override it: `(fandom:a | fandom:b) -warning:major`.
//!
//! AO3's own box accepts `|` alternation and grouping; its help file barely mentions it.
//! Leaving them out would make this language a subset of the thing it has to be at least
//! as good as, so they are here, with the cost of OR on ranking stated where it is paid.
//!
//! ## Terms
//!
//! | term | meaning |
//! | --- | --- |
//! | `coffee` | free text over title, authors and summary (bm25) |
//! | `coffee*` | prefix: coffee, coffees, coffeehouse … |
//! | `"exact phrase"` | free text, as a phrase |
//! | `fandom:x`, `character:x`, `relationship:x`, `freeform:x`, `warning:x`, `category:x` | a tag of that type |
//! | `tag:x` | a tag of any type |
//! | `fandom:(x \| y)` | a *field group*: every bare word inside is that field |
//! | `rating:mature` (or `e`) | the work's rating column |
//! | `words:>50000`, `words:1000..5000`, `kudos:>=100`, `hits:`, `bookmarks:`, `chapters:` | numbers |
//! | `complete:true` / `complete:false` | finished or not |
//! | `language:english` | case-insensitive exact |
//! | `author:somebody` | substring of the author list |
//! | `updated:2024`, `updated:>2024-06`, `updated:2020-01..2021-01` | calendar unit, bound or range |
//!
//! A bare word is **text**, not a tag: a fic reader typing "time travel" means the words.
//! Inside a field group the bare words are that field, because the reader has already
//! said which vocabulary they mean.
//!
//! ## Ranking, and what OR costs
//!
//! bm25 is a property of one FTS5 `MATCH` expression over one row set. When the whole
//! query is a conjunction, every text term goes into that one expression and relevance is
//! exact (`Ranking::Bm25`). When text sits *inside* an OR — `fandom:x | "coffee"` — there
//! is no single expression to rank by, and inventing a score for the tag-matched rows
//! would order the page by a number that means nothing. Those queries are ordered by
//! popularity and `Query::ranking()` says so, so the page can print it. Refusing them
//! would be worse: the data can answer the question, it just cannot rank it.

use crate::model::{days_from_civil, parse_ao3_date};

/// Which kind of tag a term names. `Any` omits the type predicate (`tag:`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Any,
    Fandom,
    Relationship,
    Character,
    Freeform,
    Warning,
    Category,
    Rating,
}

impl Kind {
    /// The `work_tags.tag_type` value, or `None` for `Any`. The mirror stores the plural
    /// form because that is what the AO3 page says; the language uses the singular
    /// because that is what a person types.
    pub fn tag_type(self) -> Option<&'static str> {
        match self {
            Kind::Any => None,
            Kind::Fandom => Some("fandoms"),
            Kind::Relationship => Some("relationships"),
            Kind::Character => Some("characters"),
            Kind::Freeform => Some("freeforms"),
            Kind::Warning => Some("warnings"),
            Kind::Category => Some("categories"),
            Kind::Rating => Some("ratings"),
        }
    }

    pub fn field(self) -> &'static str {
        match self {
            Kind::Any => "tag",
            Kind::Fandom => "fandom",
            Kind::Relationship => "relationship",
            Kind::Character => "character",
            Kind::Freeform => "freeform",
            Kind::Warning => "warning",
            Kind::Category => "category",
            Kind::Rating => "rating",
        }
    }

    pub fn from_field(field: &str) -> Option<Self> {
        Some(match field {
            "tag" | "tag_any" => Kind::Any,
            "fandom" | "fandoms" => Kind::Fandom,
            "relationship" | "relationships" => Kind::Relationship,
            "character" | "characters" => Kind::Character,
            "freeform" | "freeforms" | "additional_tags" => Kind::Freeform,
            "warning" | "warnings" => Kind::Warning,
            "category" | "categories" => Kind::Category,
            "rating" | "ratings" => Kind::Rating,
            _ => return None,
        })
    }
}

/// A numeric property of a work that a term may compare.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Measure {
    Words,
    Kudos,
    Hits,
    Bookmarks,
    Chapters,
}

impl Measure {
    fn column(self) -> &'static str {
        match self {
            Measure::Words => "word_count",
            Measure::Kudos => "kudos",
            Measure::Hits => "hits",
            Measure::Bookmarks => "bookmarks",
            Measure::Chapters => "chapters",
        }
    }

    pub fn field(self) -> &'static str {
        match self {
            Measure::Words => "words",
            Measure::Kudos => "kudos",
            Measure::Hits => "hits",
            Measure::Bookmarks => "bookmarks",
            Measure::Chapters => "chapters",
        }
    }

    fn from_field(field: &str) -> Option<Self> {
        Some(match field {
            "words" | "word_count" => Measure::Words,
            "kudos" => Measure::Kudos,
            "hits" => Measure::Hits,
            "bookmarks" => Measure::Bookmarks,
            "chapters" => Measure::Chapters,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cmp {
    Lt,
    Le,
    Eq,
    Ge,
    Gt,
}

impl Cmp {
    fn sql(self) -> &'static str {
        match self {
            Cmp::Lt => "<",
            Cmp::Le => "<=",
            Cmp::Eq => "=",
            Cmp::Ge => ">=",
            Cmp::Gt => ">",
        }
    }

    /// The comparator that expresses the negation without losing NULL rows.
    fn flipped(self) -> Cmp {
        match self {
            Cmp::Lt => Cmp::Ge,
            Cmp::Le => Cmp::Gt,
            Cmp::Eq => Cmp::Eq,
            Cmp::Ge => Cmp::Lt,
            Cmp::Gt => Cmp::Le,
        }
    }
}

/// One leaf of a query: a fact about a work.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Term {
    Tag { kind: Kind, name: String },
    Text { phrase: String, prefix: bool },
    Rating { name: String },
    Measure { field: Measure, cmp: Cmp, value: i64 },
    Complete(bool),
    Language { name: String },
    Author { name: String },
    /// A phrase restricted to one FTS column: `title:"the lighthouse"`. The three text
    /// columns (`title`, `authors`, `summary`) are the indexed ones; a free-text term
    /// searches all three at once, and this is how a reader says which they meant.
    TextIn { field: &'static str, phrase: String },
    /// Half-open days window over `updated_days`; either end may be absent.
    Updated { from: Option<i64>, to: Option<i64> },
}

/// A query expression tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Node {
    Term(Term),
    And(Vec<Node>),
    Or(Vec<Node>),
    Not(Box<Node>),
}

impl Node {
    pub fn contains_text(&self) -> bool {
        match self {
            Node::Term(Term::Text { .. }) | Node::Term(Term::TextIn { .. }) => true,
            Node::Term(_) => false,
            Node::And(v) | Node::Or(v) => v.iter().any(Node::contains_text),
            Node::Not(inner) => inner.contains_text(),
        }
    }
}

/// How the results can actually be ordered for this query.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ranking {
    /// Exact bm25 relevance: every text term is in one conjunction.
    Bm25,
    /// No text at all, so there is no relevance to speak of.
    None,
    /// Text exists but not in one expression: ordered by popularity, and the page says so.
    Popularity,
}

impl Ranking {
    pub fn name(self) -> &'static str {
        match self {
            Ranking::Bm25 => "bm25",
            Ranking::None => "none",
            Ranking::Popularity => "popularity",
        }
    }

    pub fn note(self) -> Option<&'static str> {
        match self {
            Ranking::Popularity => Some(
                "text inside an OR cannot be scored by bm25, so these are ordered by \
                 kudos; put the text outside the OR to rank by relevance",
            ),
            _ => None,
        }
    }
}

/// How the results are ordered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sort {
    Relevance,
    Kudos,
    Hits,
    Bookmarks,
    Words,
    Updated,
}

impl Sort {
    pub fn parse(raw: &str) -> Result<Sort, String> {
        Ok(match raw.trim().to_ascii_lowercase().as_str() {
            "" | "relevance" | "best" | "best_match" => Sort::Relevance,
            "kudos" => Sort::Kudos,
            "hits" => Sort::Hits,
            "bookmarks" => Sort::Bookmarks,
            "words" | "length" => Sort::Words,
            "updated" | "date" | "date_updated" => Sort::Updated,
            // Refused by name: a reader who asks for `comments` deserves to know the
            // column does not exist rather than to silently get kudos order.
            "comments" => {
                return Err("kindred's mirror has no comment count, so there is no \
                            comments order; the sorts are relevance, kudos, hits, \
                            bookmarks, words and updated"
                    .into())
            }
            "posted" | "published" | "date_posted" => {
                return Err("kindred's mirror has no publication date for most works, so \
                            there is no posted order; use updated"
                    .into())
            }
            other => {
                return Err(format!(
                    "unknown sort `{other}`; the sorts are relevance, kudos, hits, \
                     bookmarks, words and updated"
                ))
            }
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Sort::Relevance => "relevance",
            Sort::Kudos => "kudos",
            Sort::Hits => "hits",
            Sort::Bookmarks => "bookmarks",
            Sort::Words => "words",
            Sort::Updated => "updated",
        }
    }
}

/// A parsed query.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Query {
    pub root: Option<Node>,
    pub sort: Sort,
    pub limit: usize,
    pub offset: usize,
}

impl Default for Query {
    fn default() -> Self {
        Self { root: None, sort: Sort::Relevance, limit: 50, offset: 0 }
    }
}

impl Query {
    pub fn is_empty(&self) -> bool {
        self.root.is_none()
    }

    pub fn has_text(&self) -> bool {
        self.root.as_ref().is_some_and(Node::contains_text)
    }

    /// How this query can be ordered, and therefore what the page may promise.
    pub fn ranking(&self) -> Ranking {
        let Some(root) = &self.root else { return Ranking::None };
        if !root.contains_text() {
            return Ranking::None;
        }
        if self.fast_match().is_some() {
            Ranking::Bm25
        } else {
            Ranking::Popularity
        }
    }

    /// The single `MATCH` expression this query can use, if it has one.
    ///
    /// It exists when the query is a conjunction whose text leaves are all positive or
    /// negated at the top level: then every text term goes into one FTS5 expression, the
    /// join does the filtering, and bm25 ranks the page exactly. Text anywhere else
    /// returns `None` and the emitter uses a correlated subquery per text leaf instead.
    pub fn fast_match(&self) -> Option<String> {
        let root = self.root.as_ref()?;
        let mut positives = Vec::new();
        let mut negatives = Vec::new();
        if !collect_conjunctive_text(root, &mut positives, &mut negatives) {
            return None;
        }
        if positives.is_empty() {
            return None;
        }
        let mut expr = positives.join(" AND ");
        for neg in negatives {
            expr.push_str(" NOT ");
            expr.push_str(&neg);
        }
        Some(expr)
    }

    pub fn describe(&self) -> Vec<String> {
        match &self.root {
            None => Vec::new(),
            Some(root) => vec![describe_node(root)],
        }
    }
}

fn collect_conjunctive_text(
    node: &Node,
    positives: &mut Vec<String>,
    negatives: &mut Vec<String>,
) -> bool {
    match node {
        Node::Term(Term::Text { phrase, prefix }) => {
            positives.push(fts_phrase(phrase, *prefix));
            true
        }
        Node::Term(Term::TextIn { field, phrase }) => {
            positives.push(format!("{field}:{}", fts_phrase(phrase, false)));
            true
        }
        Node::Term(_) => true,
        Node::And(children) => children
            .iter()
            .all(|c| collect_conjunctive_text(c, positives, negatives)),
        Node::Or(children) => !children.iter().any(Node::contains_text),
        Node::Not(inner) => match inner.as_ref() {
            Node::Term(Term::Text { phrase, prefix }) => {
                negatives.push(fts_phrase(phrase, *prefix));
                true
            }
            other => !other.contains_text(),
        },
    }
}

/// A text leaf as an FTS5 expression: a quoted phrase, or a bare token with a trailing
/// `*` so FTS5 prefix-matches it.
pub fn fts_phrase(phrase: &str, prefix: bool) -> String {
    if prefix {
        let mut words: Vec<&str> = phrase.split_whitespace().collect();
        if words.len() == 1 {
            return format!("{}*", sanitise_token(words[0]));
        }
        let last = words.pop().unwrap_or_default();
        let head = format!("\"{}\"", words.join(" ").replace('"', "\"\""));
        return format!("{head} AND {}*", sanitise_token(last));
    }
    format!("\"{}\"", phrase.replace('"', "\"\""))
}

/// A token FTS5 will accept unquoted: anything that is not a letter or digit becomes a
/// space, so a reader's `coffee*/` cannot become syntax.
fn sanitise_token(raw: &str) -> String {
    raw.chars()
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

// ------------------------------------------------------------------ tokenising

#[derive(Debug, Clone, PartialEq, Eq)]
enum Tok {
    LParen,
    RParen,
    Or,
    And,
    Not,
    /// A field name followed by `(`: every bare word inside belongs to the field.
    FieldGroup(String),
    /// `field:value`, value already unquoted.
    FieldValue(String, String),
    Word { text: String, quoted: bool },
}

fn tokenise(raw: &str) -> Result<Vec<Tok>, String> {
    let mut toks = Vec::new();
    let chars: Vec<char> = raw.chars().collect();
    let mut i = 0;

    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        match c {
            '(' => {
                toks.push(Tok::LParen);
                i += 1;
            }
            ')' => {
                toks.push(Tok::RParen);
                i += 1;
            }
            '|' => {
                toks.push(Tok::Or);
                i += 1;
            }
            '&' => {
                toks.push(Tok::And);
                i += 1;
            }
            '!' => {
                toks.push(Tok::Not);
                i += 1;
            }
            '-' => {
                // A `-` at the start of a token negates. A `-` inside a word (`fix-it`)
                // never reaches here: the word scanner consumes it.
                toks.push(Tok::Not);
                i += 1;
            }
            _ => {
                let (word, next) = scan_word(&chars, i)?;
                toks.push(classify_word(word));
                i = next;
            }
        }
    }
    Ok(toks)
}

fn scan_word(chars: &[char], start: usize) -> Result<(String, usize), String> {
    let mut i = start;
    let mut out = String::new();
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() || matches!(c, '(' | ')' | '|' | '&') {
            break;
        }
        // A field value may be quoted: `fandom:"Harry Potter"`.
        if c == '"' {
            let (inner, next) = scan_quoted(chars, i)?;
            out.push('\u{1}');
            out.push_str(&inner);
            i = next;
            continue;
        }
        out.push(c);
        i += 1;
    }
    Ok((out, i))
}

fn scan_quoted(chars: &[char], start: usize) -> Result<(String, usize), String> {
    let mut i = start + 1;
    let mut out = String::new();
    while i < chars.len() {
        match chars[i] {
            '"' => return Ok((out, i + 1)),
            c => out.push(c),
        }
        i += 1;
    }
    Err("unclosed quote: add the closing \"".into())
}

/// Turn a scanned word into the token it is: an operator word, a field, or text.
///
/// A quoted segment inside a word is marked with `\u{1}` so the token knows it was
/// written as a phrase — `"coffee shop"` is a phrase, `coffee*` is a prefix query.
fn classify_word(word: String) -> Tok {
    let quoted = word.contains('\u{1}');
    let plain = word.replace('\u{1}', "");
    if let Some((field, rest)) = plain.split_once(':') {
        let field_lc = field.to_ascii_lowercase();
        if is_field(&field_lc) {
            if rest.is_empty() && !quoted {
                return Tok::FieldGroup(field_lc);
            }
            return Tok::FieldValue(field_lc, rest.to_string());
        }
    }
    if quoted {
        return Tok::Word { text: plain, quoted: true };
    }
    match plain.to_ascii_uppercase().as_str() {
        "OR" => return Tok::Or,
        "AND" => return Tok::And,
        "NOT" => return Tok::Not,
        _ => {}
    }
    Tok::Word { text: plain, quoted: false }
}

// ------------------------------------------------------------------ parsing

struct Parser {
    toks: Vec<Tok>,
    pos: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.pos)
    }

    fn next(&mut self) -> Option<Tok> {
        let t = self.toks.get(self.pos).cloned();
        if t.is_some() {
            self.pos += 1;
        }
        t
    }

    fn parse_or(&mut self, ctx: Option<Kind>) -> Result<Option<Node>, String> {
        let mut branches: Vec<Node> = self.parse_and(ctx)?.into_iter().collect();
        while matches!(self.peek(), Some(Tok::Or)) {
            self.pos += 1;
            if let Some(node) = self.parse_and(ctx)? {
                branches.push(node);
            }
        }
        Ok(match branches.len() {
            0 => None,
            1 => Some(branches.pop().unwrap()),
            _ => Some(Node::Or(branches)),
        })
    }

    fn parse_and(&mut self, ctx: Option<Kind>) -> Result<Option<Node>, String> {
        let mut branches: Vec<Node> = Vec::new();
        loop {
            match self.peek() {
                None | Some(Tok::RParen) | Some(Tok::Or) => break,
                Some(Tok::And) => {
                    self.pos += 1;
                    continue;
                }
                _ => {}
            }
            match self.parse_not(ctx)? {
                Some(node) => branches.push(node),
                None => break,
            }
        }
        Ok(match branches.len() {
            0 => None,
            1 => Some(branches.pop().unwrap()),
            _ => Some(Node::And(branches)),
        })
    }

    fn parse_not(&mut self, ctx: Option<Kind>) -> Result<Option<Node>, String> {
        if matches!(self.peek(), Some(Tok::Not)) {
            self.pos += 1;
            let Some(inner) = self.parse_not(ctx)? else {
                return Err("`-` needs something to negate".into());
            };
            // Double negation cancels, so `--text` is `text` rather than an error.
            return Ok(Some(match inner {
                Node::Not(x) => *x,
                other => Node::Not(Box::new(other)),
            }));
        }
        self.parse_primary(ctx)
    }

    fn parse_primary(&mut self, ctx: Option<Kind>) -> Result<Option<Node>, String> {
        match self.next() {
            None => Ok(None),
            Some(Tok::LParen) => {
                let inner = self.parse_or(ctx)?;
                match self.next() {
                    Some(Tok::RParen) => Ok(inner),
                    _ => Err("unclosed ( — add the closing )".into()),
                }
            }
            Some(Tok::FieldGroup(field)) => {
                // `fandom:(a | b)` — the field applies to every bare word inside.
                match self.next() {
                    Some(Tok::LParen) => {}
                    _ => return Err(format!("`{field}:` needs ( … ) or a value")),
                }
                let inner_ctx = Kind::from_field(&field).or(Some(Kind::Any));
                let inner = self.parse_or(inner_ctx)?;
                match self.next() {
                    Some(Tok::RParen) => Ok(inner),
                    _ => Err("unclosed ( — add the closing )".into()),
                }
            }
            Some(Tok::FieldValue(field, value)) => Ok(Some(self.leaf_node(&field, &value)?)),
            Some(Tok::Word { text, quoted }) => {
                if let Some(kind) = ctx {
                    // Inside a field group a bare word is that field's tag.
                    let phrase = text.trim().to_string();
                    if phrase.is_empty() {
                        return Ok(None);
                    }
                    return Ok(Some(Node::Term(Term::Tag { kind, name: phrase })));
                }
                let prefix = !quoted && text.ends_with('*');
                let phrase = text.trim_end_matches('*').trim().to_string();
                if phrase.is_empty() {
                    return Ok(None);
                }
                Ok(Some(Node::Term(Term::Text { phrase, prefix })))
            }
            Some(Tok::RParen) => Err("unexpected ) — remove it or add the (".into()),
            Some(Tok::Or) => Err("`|` needs a term on both sides".into()),
            Some(Tok::And) => Err("`&` needs a term on both sides".into()),
            Some(Tok::Not) => unreachable!("handled by parse_not"),
        }
    }

    /// A `field:value` term. A numeric range expands into an `And` of two comparisons.
    fn leaf_node(&mut self, field: &str, value: &str) -> Result<Node, String> {
        if value.is_empty() {
            return Err(format!("`{field}:` needs a value"));
        }
        if let Some(kind) = Kind::from_field(field) {
            if kind == Kind::Rating {
                let name = normalise_rating(value).ok_or_else(|| {
                    format!(
                        "`rating:` takes not rated, general, teen, mature or explicit \
                         (got `{value}`)"
                    )
                })?;
                return Ok(Node::Term(Term::Rating { name }));
            }
            return Ok(Node::Term(Term::Tag { kind, name: value.to_string() }));
        }
        if let Some(measure) = Measure::from_field(field) {
            let bounds = parse_measure_value(value).ok_or_else(|| {
                format!(
                    "`{field}:` expects a number, a comparison or a range \
                     (50000, >50000, 1000..5000); got `{value}`"
                )
            })?;
            let nodes: Vec<Node> = bounds
                .into_iter()
                .map(|(cmp, n)| Node::Term(Term::Measure { field: measure, cmp, value: n }))
                .collect();
            return Ok(match nodes.len() {
                1 => nodes.into_iter().next().unwrap(),
                _ => Node::And(nodes),
            });
        }
        let term = match field {
            "complete" => {
                let yes = match value.to_ascii_lowercase().as_str() {
                    "true" | "yes" | "1" => true,
                    "false" | "no" | "0" => false,
                    other => {
                        return Err(format!("`complete:` takes true or false (got `{other}`)"))
                    }
                };
                Term::Complete(yes)
            }
            "language" => Term::Language { name: value.to_string() },
            "author" => Term::Author { name: value.to_string() },
            "title" => Term::TextIn { field: "title", phrase: value.to_string() },
            "summary" => Term::TextIn { field: "summary", phrase: value.to_string() },
            "authors" => Term::TextIn { field: "authors", phrase: value.to_string() },
            "updated" => parse_updated(value)?,
            "crossover" => {
                return Err("`crossover:` is not available: kindred's mirror does not \
                            store AO3's crossover flag. Write `(fandom:a | fandom:b)` \
                            instead, which is what the flag means."
                    .into())
            }
            "sort" => {
                return Err("`sort:` is a URL parameter here, not a term: use `&sort=kudos`"
                    .into())
            }
            other => return Err(format!("`{other}:` is not a field this search knows")),
        };
        Ok(Node::Term(term))
    }
}

fn parse_measure_value(raw: &str) -> Option<Vec<(Cmp, i64)>> {
    let raw = raw.trim();
    if let Some((a, b)) = raw.split_once("..") {
        let mut out = Vec::new();
        if !a.trim().is_empty() {
            out.push((Cmp::Ge, a.trim().parse::<i64>().ok()?));
        }
        if !b.trim().is_empty() {
            out.push((Cmp::Le, b.trim().parse::<i64>().ok()?));
        }
        return if out.is_empty() { None } else { Some(out) };
    }
    let (cmp, n) = if let Some(r) = raw.strip_prefix(">=") {
        (Cmp::Ge, r)
    } else if let Some(r) = raw.strip_prefix("<=") {
        (Cmp::Le, r)
    } else if let Some(r) = raw.strip_prefix('>') {
        (Cmp::Gt, r)
    } else if let Some(r) = raw.strip_prefix('<') {
        (Cmp::Lt, r)
    } else if let Some(r) = raw.strip_prefix('=') {
        (Cmp::Eq, r)
    } else {
        (Cmp::Eq, raw)
    };
    Some(vec![(cmp, n.trim().parse::<i64>().ok()?)])
}

/// A calendar expression as a half-open day window: `(from, to)` where `to` is the first
/// day that does **not** count, so consecutive windows tile.
fn parse_span(raw: &str) -> Result<(i64, i64), String> {
    let raw = raw.trim();
    let parts: Vec<i64> = raw
        .split('-')
        .map(|p| p.parse::<i64>())
        .collect::<Result<_, _>>()
        .map_err(|_| {
            format!(
                "`{raw}` is not a date; write 2024, 2024-06, 2024-06-15 or a range like \
                 2020-01..2021-01"
            )
        })?;
    let (from, to) = match parts.as_slice() {
        [y] if (1950..=2100).contains(y) => {
            (days_from_civil(*y, 1, 1), days_from_civil(*y + 1, 1, 1))
        }
        [y, m] if (1950..=2100).contains(y) && (1..=12).contains(m) => {
            let (ny, nm) = if *m == 12 { (*y + 1, 1) } else { (*y, *m + 1) };
            (days_from_civil(*y, *m, 1), days_from_civil(ny, nm, 1))
        }
        [y, m, d] if (1950..=2100).contains(y) && (1..=12).contains(m) && (1..=31).contains(d) => {
            (days_from_civil(*y, *m, *d), days_from_civil(*y, *m, *d) + 1)
        }
        _ => {
            return Err(format!(
                "`{raw}` is not a date; write 2024, 2024-06, 2024-06-15 or a range like \
                 2020-01..2021-01"
            ))
        }
    };
    Ok((from, to))
}

fn parse_updated(raw: &str) -> Result<Term, String> {
    let raw = raw.trim();
    let (from, to) = if let Some((a, b)) = raw.split_once("..") {
        let from = if a.trim().is_empty() { None } else { Some(parse_span(a)?.0) };
        let to = if b.trim().is_empty() { None } else { Some(parse_span(b)?.1) };
        (from, to)
    } else if let Some(rest) = raw.strip_prefix(">=") {
        (Some(parse_span(rest)?.0), None)
    } else if let Some(rest) = raw.strip_prefix('>') {
        (Some(parse_span(rest)?.1), None)
    } else if let Some(rest) = raw.strip_prefix("<=") {
        (None, Some(parse_span(rest)?.1))
    } else if let Some(rest) = raw.strip_prefix('<') {
        (None, Some(parse_span(rest)?.0))
    } else {
        let (from, to) = parse_span(raw)?;
        (Some(from), Some(to))
    };
    Ok(Term::Updated { from, to })
}

fn normalise_rating(raw: &str) -> Option<String> {
    let key = raw.trim().to_ascii_lowercase();
    Some(
        match key.as_str() {
            "m" | "mature" => "Mature",
            "e" | "explicit" => "Explicit",
            "t" | "teen" | "teen and up audiences" => "Teen And Up Audiences",
            "g" | "general" | "general audiences" => "General Audiences",
            "not rated" | "unrated" | "none" => "Not Rated",
            _ => return None,
        }
        .to_string(),
    )
}

/// Every field the language knows, with a value it accepts. One list, used by the parser
/// and by the search box's "is this a filter or a word" question — a second copy of this
/// list goes stale, which is the reason suki keeps one too.
pub const FIELDS: [(&str, &str); 23] = [
    ("tag", "slow burn"),
    ("tag_any", "slow burn"),
    ("fandom", "harry potter"),
    ("relationship", "a/b"),
    ("character", "hermione"),
    ("freeform", "slow burn"),
    ("warning", "graphic depictions of violence"),
    ("category", "m/m"),
    ("rating", "mature"),
    ("words", ">50000"),
    ("kudos", ">=100"),
    ("hits", ">1000"),
    ("bookmarks", ">=10"),
    ("chapters", ">1"),
    ("complete", "true"),
    ("language", "english"),
    ("author", "somebody"),
    ("title", "a word in the title"),
    ("summary", "a word in the summary"),
    ("authors", "an author name"),
    ("updated", "2024"),
    ("sort", "kudos"),
    ("crossover", "true"),
];

pub fn is_field(field: &str) -> bool {
    FIELDS.iter().any(|(name, _)| *name == field)
}

/// The `field:value` words in a piece of text, so the search box can offer the language
/// instead of guessing at it. A field group (`fandom:(…)`) is not a word and is not
/// reported here: once a reader is inside a group, the box stays out of their way.
pub fn fields_in(text: &str) -> Vec<&str> {
    text.split_whitespace()
        .filter(|word| {
            let body = word.strip_prefix('-').unwrap_or(word);
            body.split_once(':')
                .is_some_and(|(field, _)| is_field(field))
        })
        .collect()
}

/// The query rail: every field with a one-line hint, in the order the UI shows them.
pub fn field_hints() -> Vec<(&'static str, &'static str)> {
    vec![
        ("fandom:", "harry potter · fandom:(a | b)"),
        ("relationship:", "a/b"),
        ("character:", "hermione"),
        ("freeform:", "slow burn"),
        ("warning:", "no archive warnings apply"),
        ("rating:", "mature"),
        ("words:", ">50000 or 1000..5000"),
        ("kudos:", ">=100"),
        ("hits:", ">1000"),
        ("bookmarks:", ">=10"),
        ("chapters:", ">1"),
        ("complete:", "true"),
        ("language:", "english"),
        ("author:", "a name"),
        ("title:", "a word in the title"),
        ("summary:", "a word in the summary"),
        ("authors:", "an author name"),
        ("updated:", "2024 or 2020-01..2021-01"),
    ]
}

/// Parse a query string.
///
/// The parser is total: every input is either a `Query` or a message a reader can act on.
/// It never silently drops a term — a dropped `fandom:` would return the whole corpus with
/// a confident face.
pub fn parse(raw: &str) -> Result<Query, String> {
    let toks = tokenise(raw)?;
    if toks.is_empty() {
        return Ok(Query::default());
    }
    let mut p = Parser { toks, pos: 0 };
    let root = p.parse_or(None)?;
    if p.pos < p.toks.len() {
        return Err(match &p.toks[p.pos] {
            Tok::RParen => "unexpected ) — remove it or add the (".to_string(),
            _ => "the query did not parse to the end; check the operators".to_string(),
        });
    }
    Ok(Query { root, ..Query::default() })
}

// ------------------------------------------------------------------ describing

fn describe_node(node: &Node) -> String {
    match node {
        Node::Term(t) => describe_term(t),
        Node::And(children) => children.iter().map(describe_node).collect::<Vec<_>>().join(" and "),
        Node::Or(children) => format!(
            "({})",
            children.iter().map(describe_node).collect::<Vec<_>>().join(" or ")
        ),
        Node::Not(inner) => format!("not {}", describe_node(inner)),
    }
}

fn describe_term(t: &Term) -> String {
    match t {
        Term::Tag { kind, name } => format!("{}: {name}", kind.field()),
        Term::Text { phrase, prefix } => {
            if *prefix {
                format!("text starting {phrase}")
            } else {
                format!("text \u{201c}{phrase}\u{201d}")
            }
        }
        Term::Rating { name } => format!("rating: {name}"),
        Term::Measure { field, cmp, value } => {
            let op = match cmp {
                Cmp::Lt => "less than",
                Cmp::Le => "at most",
                Cmp::Eq => "exactly",
                Cmp::Ge => "at least",
                Cmp::Gt => "more than",
            };
            format!("{op} {value} {}", field.field())
        }
        Term::Complete(true) => "complete works".into(),
        Term::Complete(false) => "works in progress".into(),
        Term::Language { name } => format!("language: {name}"),
        Term::Author { name } => format!("author matching {name}"),
        Term::TextIn { field, phrase } => format!("{field} containing \u{201c}{phrase}\u{201d}"),
        Term::Updated { from, to } => match (from, to) {
            (Some(_), Some(_)) => "updated in that period".into(),
            (Some(_), None) => "updated since".into(),
            (None, Some(_)) => "updated before".into(),
            (None, None) => "any date".into(),
        },
    }
}

// ------------------------------------------------------------------ SQL

/// The SQL a query becomes, plus its parameters in bind order.
///
/// The schema contract (`src/search_db.rs` creates it):
///
/// ```text
/// works(id, title, authors, summary, rating, word_count, hits, kudos, bookmarks,
///       chapters, complete, language, updated_days)
/// fts(title, authors, summary)   -- FTS5, content=works, content_rowid=id
/// tags(work_id, name COLLATE NOCASE, kind)
/// ```
pub struct Sql {
    pub where_sql: String,
    pub params: Vec<rusqlite::types::Value>,
    /// The MATCH expression when the query has one; bound before the filter parameters.
    pub match_sql: Option<String>,
    pub order_sql: String,
    pub ranking: Ranking,
    pub limit: usize,
    pub offset: usize,
}

/// Build the `WHERE` clause. Every predicate is in it, so the `LIMIT` counts works that
/// passed all of them.
pub fn to_sql(q: &Query) -> Sql {
    let match_sql = q.fast_match();
    let ranking = q.ranking();
    let mut params: Vec<rusqlite::types::Value> = Vec::new();

    let where_sql = match &q.root {
        None => "1".to_string(),
        Some(root) => {
            let mut e = Emit { sql: String::new(), params: &mut params, covered: match_sql.is_some() };
            e.node(root, false);
            if e.sql.is_empty() {
                "1".to_string()
            } else {
                e.sql
            }
        }
    };

    let order_sql = match q.sort {
        Sort::Relevance if ranking == Ranking::Bm25 => "bm25(fts), w.kudos DESC".to_string(),
        Sort::Relevance => "w.kudos DESC, w.id DESC".to_string(),
        Sort::Kudos => "w.kudos DESC, w.id DESC".to_string(),
        Sort::Hits => "w.hits DESC, w.id DESC".to_string(),
        Sort::Bookmarks => "w.bookmarks DESC, w.id DESC".to_string(),
        Sort::Words => "w.word_count DESC, w.id DESC".to_string(),
        Sort::Updated => "w.updated_days DESC, w.id DESC".to_string(),
    };

    Sql {
        where_sql,
        params,
        match_sql,
        order_sql,
        ranking,
        limit: q.limit,
        offset: q.offset,
    }
}

struct Emit<'a> {
    sql: String,
    params: &'a mut Vec<rusqlite::types::Value>,
    /// When the query is one conjunction, its text leaves are covered by the join's MATCH
    /// and must not be emitted again here (that would be a second, slower query).
    covered: bool,
}

impl Emit<'_> {
    fn push(&mut self, s: &str) {
        if !self.sql.is_empty() {
            self.sql.push(' ');
        }
        self.sql.push_str(s);
    }

    fn node(&mut self, node: &Node, negated: bool) {
        match node {
            Node::Term(term) => self.term(term, negated),
            Node::And(children) => {
                // De Morgan: NOT(a AND b) = NOT a OR NOT b. Emitting it this way keeps
                // each child's NULL behaviour instead of wrapping the conjunction in a
                // NOT that would drop unknown rows.
                let joiner = if negated { " OR " } else { " AND " };
                self.push("(");
                for (i, child) in children.iter().enumerate() {
                    if i > 0 {
                        self.push(joiner);
                    }
                    self.node(child, negated);
                }
                self.push(")");
            }
            Node::Or(children) => {
                let joiner = if negated { " AND " } else { " OR " };
                self.push("(");
                for (i, child) in children.iter().enumerate() {
                    if i > 0 {
                        self.push(joiner);
                    }
                    self.node(child, negated);
                }
                self.push(")");
            }
            Node::Not(inner) => self.node(inner, !negated),
        }
    }

    fn term(&mut self, term: &Term, negated: bool) {
        match term {
            Term::TextIn { field, phrase } => {
                if self.covered && !negated {
                    self.push("1");
                    return;
                }
                let expr = format!("{field}:{}", fts_phrase(phrase, false));
                if negated {
                    self.push("w.id NOT IN (SELECT rowid FROM fts WHERE fts MATCH ?)");
                } else {
                    self.push("w.id IN (SELECT rowid FROM fts WHERE fts MATCH ?)");
                }
                self.params.push(expr.into());
            }
            Term::Text { phrase, prefix } => {
                if self.covered && !negated {
                    // Covered by the join's MATCH, which is exactly when `fast_match`
                    // exists. Emitting it again would scan twice.
                    self.push("1");
                    return;
                }
                let expr = fts_phrase(phrase, *prefix);
                if negated {
                    self.push("w.id NOT IN (SELECT rowid FROM fts WHERE fts MATCH ?)");
                } else {
                    self.push("w.id IN (SELECT rowid FROM fts WHERE fts MATCH ?)");
                }
                self.params.push(expr.into());
            }
            Term::Tag { kind, name } => {
                let mut c = String::new();
                if negated {
                    c.push_str("NOT ");
                }
                c.push_str("EXISTS (SELECT 1 FROM tags t WHERE t.work_id = w.id AND t.name = ?");
                self.params.push(name.clone().into());
                if let Some(ty) = kind.tag_type() {
                    c.push_str(" AND t.kind = ?");
                    self.params.push(ty.to_string().into());
                }
                c.push(')');
                self.push(&c);
            }
            Term::Rating { name } => {
                if negated {
                    self.push("(w.rating IS NULL OR w.rating <> ? COLLATE NOCASE)");
                } else {
                    self.push("w.rating = ? COLLATE NOCASE");
                }
                self.params.push(name.clone().into());
            }
            Term::Measure { field, cmp, value } => {
                if *cmp == Cmp::Eq && negated {
                    self.push(&format!("w.{} IS NOT ?", field.column()));
                } else {
                    let cmp = if negated { cmp.flipped() } else { *cmp };
                    self.push(&format!("w.{} {} ?", field.column(), cmp.sql()));
                }
                self.params.push((*value).into());
            }
            Term::Complete(yes) => {
                let want = if negated { !*yes } else { *yes };
                self.push(&format!("w.complete = {}", if want { 1 } else { 0 }));
            }
            Term::Language { name } => {
                if negated {
                    self.push("(w.language IS NULL OR w.language <> ? COLLATE NOCASE)");
                } else {
                    self.push("w.language = ? COLLATE NOCASE");
                }
                self.params.push(name.clone().into());
            }
            Term::Author { name } => {
                if negated {
                    self.push("w.authors NOT LIKE ?");
                } else {
                    self.push("w.authors LIKE ?");
                }
                self.params.push(format!("%{name}%").into());
            }
            Term::Updated { from, to } => {
                let mut parts: Vec<String> = Vec::new();
                if let Some(from) = from {
                    parts.push(if negated {
                        "(w.updated_days IS NULL OR w.updated_days < ?)".into()
                    } else {
                        "w.updated_days >= ?".into()
                    });
                    self.params.push((*from).into());
                }
                if let Some(to) = to {
                    parts.push(if negated {
                        "(w.updated_days IS NULL OR w.updated_days >= ?)".into()
                    } else {
                        "w.updated_days < ?".into()
                    });
                    self.params.push((*to).into());
                }
                match parts.len() {
                    0 => self.push("1"),
                    1 => {
                        let p = parts.pop().unwrap_or_default();
                        self.push(&p);
                    }
                    _ => {
                        // A window is a conjunction; its negation is a disjunction.
                        let joiner = if negated { " OR " } else { " AND " };
                        self.push(&format!("({})", parts.join(joiner)));
                    }
                }
            }
        }
    }
}

/// Days since the epoch for a date the mirror stores in either of its two shapes: AO3's
/// display form and ISO. Used when `src/search_db.rs` builds `updated_days`.
pub fn date_to_days(raw: &str) -> Option<i64> {
    if let Some(d) = parse_ao3_date(raw) {
        return Some(d);
    }
    let date = raw.split('T').next().unwrap_or(raw);
    let mut parts = date.split('-');
    let y: i64 = parts.next()?.parse().ok()?;
    let m: i64 = parts.next()?.parse().ok()?;
    let d: i64 = parts.next()?.parse().ok()?;
    if !(1950..=2100).contains(&y) || !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    Some(days_from_civil(y, m, d))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn q(raw: &str) -> Query {
        parse(raw).expect("parses")
    }

    #[test]
    fn a_bare_word_is_text_not_a_tag() {
        assert_eq!(
            q("coffee").root,
            Some(Node::Term(Term::Text { phrase: "coffee".into(), prefix: false }))
        );
    }

    #[test]
    fn consecutive_words_are_an_and_of_text_terms() {
        assert_eq!(
            q("time travel").root,
            Some(Node::And(vec![
                Node::Term(Term::Text { phrase: "time".into(), prefix: false }),
                Node::Term(Term::Text { phrase: "travel".into(), prefix: false }),
            ]))
        );
    }

    #[test]
    fn precedence_is_not_then_and_then_or() {
        // a | b c  ==  a | (b AND c)
        match q("a | b c").root.unwrap() {
            Node::Or(v) => {
                assert_eq!(v.len(), 2);
                assert!(matches!(v[1], Node::And(_)));
            }
            other => panic!("expected Or, got {other:?}"),
        }
        // (a | b) c  ==  (a OR b) AND c
        assert!(matches!(q("(a | b) c").root.unwrap(), Node::And(ref v) if v.len() == 2));
    }

    #[test]
    fn parentheses_group_and_a_group_is_negatable() {
        match q("-(fandom:a | fandom:b)").root.unwrap() {
            Node::Not(inner) => assert!(matches!(*inner, Node::Or(_))),
            other => panic!("expected Not(Or), got {other:?}"),
        }
    }

    #[test]
    fn a_field_group_makes_every_bare_word_that_field() {
        match q("fandom:(harry | naruto)").root.unwrap() {
            Node::Or(v) => {
                assert_eq!(v[0], Node::Term(Term::Tag { kind: Kind::Fandom, name: "harry".into() }));
                assert_eq!(v[1], Node::Term(Term::Tag { kind: Kind::Fandom, name: "naruto".into() }));
            }
            other => panic!("expected Or, got {other:?}"),
        }
    }

    #[test]
    fn explicit_operators_are_accepted_as_words() {
        assert_eq!(q("a OR b"), q("a | b"));
        assert_eq!(q("a AND b"), q("a b"));
        assert_eq!(q("NOT a"), q("-a"));
    }

    #[test]
    fn double_negation_cancels() {
        assert_eq!(q("--a"), q("a"));
        assert_eq!(q("NOT NOT a"), q("a"));
    }

    #[test]
    fn a_trailing_star_is_a_prefix_query_and_a_quote_is_not() {
        assert!(matches!(q("coffee*").root.unwrap(), Node::Term(Term::Text { prefix: true, .. })));
        assert!(matches!(q(r#""coffee shop""#).root.unwrap(), Node::Term(Term::Text { prefix: false, .. })));
        assert_eq!(fts_phrase("coffee", true), "coffee*");
    }

    #[test]
    fn measures_accept_comparisons_ranges_and_plain_numbers() {
        match q("words:1000..5000").root.unwrap() {
            Node::And(v) => {
                assert_eq!(v.len(), 2, "a range is two comparisons");
                assert_eq!(
                    v[0],
                    Node::Term(Term::Measure { field: Measure::Words, cmp: Cmp::Ge, value: 1000 })
                );
            }
            other => panic!("expected And, got {other:?}"),
        }
        assert_eq!(
            q("kudos:>=100").root.unwrap(),
            Node::Term(Term::Measure { field: Measure::Kudos, cmp: Cmp::Ge, value: 100 })
        );
    }

    #[test]
    fn calendar_years_tile_without_a_gap() {
        let a = parse_span("2024").unwrap();
        let b = parse_span("2025").unwrap();
        assert_eq!(a.1, b.0, "2024 must end exactly where 2025 starts");
    }

    #[test]
    fn errors_are_actions_not_apologies() {
        assert!(parse(r#"fandom:"harry"#).unwrap_err().contains("unclosed quote"));
        assert!(parse("(a | b").unwrap_err().contains("unclosed ("));
        assert!(parse("words:lots").unwrap_err().contains("words:"));
        assert!(Sort::parse("comments").unwrap_err().contains("no comment count"));
        assert!(parse("crossover:true").unwrap_err().contains("fandom:"));
    }

    #[test]
    fn a_conjunction_gets_one_match_expression() {
        let query = q(r#"coffee freeform:"slow burn" words:>1000"#);
        let m = query.fast_match().expect("conjunction has one expression");
        assert_eq!(m, "\"coffee\"", "only text goes into MATCH; the tag is a filter");
        assert_eq!(query.ranking(), Ranking::Bm25);
        let sql = to_sql(&query);
        assert!(sql.where_sql.contains("EXISTS"), "{}", sql.where_sql);
        assert!(sql.where_sql.contains("w.word_count > ?"), "{}", sql.where_sql);
    }

    #[test]
    fn a_negated_text_term_rides_in_the_same_expression() {
        let query = q(r#"coffee -"decaf""#);
        let m = query.fast_match().unwrap();
        assert_eq!(m, "\"coffee\" NOT \"decaf\"", "one expression, both terms");
    }

    #[test]
    fn text_inside_an_or_has_no_single_expression_and_says_so() {
        let query = q("fandom:x | coffee");
        assert!(query.fast_match().is_none());
        assert_eq!(query.ranking(), Ranking::Popularity);
        assert!(query.ranking().note().is_some());
        let sql = to_sql(&query);
        assert!(sql.where_sql.contains(" OR "), "{}", sql.where_sql);
        assert!(sql.where_sql.contains("fts MATCH ?"), "{}", sql.where_sql);
        assert_eq!(sql.params.len(), 3, "tag name, tag kind, and the MATCH expression");
    }

    #[test]
    fn a_filter_only_query_has_no_relevance_to_speak_of() {
        let query = q("fandom:x");
        assert_eq!(query.ranking(), Ranking::None);
        let sql = to_sql(&query);
        assert!(sql.order_sql.starts_with("w.kudos DESC"));
        assert!(sql.match_sql.is_none());
    }

    #[test]
    fn negation_of_a_conjunction_is_a_disjunction_of_negations() {
        let sql = to_sql(&q("-(fandom:a character:b)"));
        assert!(sql.where_sql.contains("NOT EXISTS"), "{}", sql.where_sql);
        assert!(sql.where_sql.contains(" OR "), "{}", sql.where_sql);
    }

    #[test]
    fn a_conjunctive_query_does_not_emit_its_text_twice() {
        // The join's MATCH covers it; emitting the subquery as well would be a second,
        // slower scan and would double-bind the parameters.
        let sql = to_sql(&q("coffee freeform:x"));
        assert!(!sql.where_sql.contains("fts MATCH"), "{}", sql.where_sql);
        assert_eq!(sql.params.len(), 2, "tag name + kind");
    }

    #[test]
    fn fields_in_finds_filters_and_ignores_words() {
        assert_eq!(
            fields_in("slow burn words:>1000 -fandom:x"),
            vec!["words:>1000", "-fandom:x"]
        );
    }

    #[test]
    fn describe_reads_the_tree_back() {
        let d = q(r#"(fandom:a | fandom:b) -warning:major words:>1000"#).describe().join(" ");
        assert!(d.contains("or"), "{d}");
        assert!(d.contains("not warning: major"), "{d}");
        assert!(d.contains("more than 1000 words"), "{d}");
    }

    #[test]
    fn a_column_scoped_phrase_joins_the_one_match_expression() {
        // title:/summary:/authors: are FTS column filters, so in a conjunction they belong in
        // the same MATCH as free text (that is what keeps bm25 meaningful). Before this, the
        // only way to search a title was to search every indexed column and hope.
        let parsed = q(r#"title:"the lighthouse" coffee"#);
        let sql = to_sql(&parsed);
        let expr = sql.match_sql.clone().unwrap_or_default();
        assert!(expr.contains("title:"), "match expression: {expr}");
        assert!(expr.contains("coffee"), "match expression: {expr}");

        let alone = to_sql(&q(r#"summary:"found family""#));
        assert!(alone.match_sql.unwrap_or_default().starts_with("summary:"));
    }

    #[test]
    fn a_negated_column_phrase_is_a_subquery_not_a_positive_match() {
        let sql = to_sql(&q(r#"-title:coffee freeform:x"#));
        assert!(
            sql.where_sql.contains("NOT IN (SELECT rowid FROM fts"),
            "{}",
            sql.where_sql
        );
    }

    #[test]
    fn the_field_hints_offer_the_text_columns() {
        let hints = field_hints();
        assert!(hints.iter().any(|(f, _)| f.trim_end_matches(':') == "title"));
        assert!(hints.iter().any(|(f, _)| f.trim_end_matches(':') == "summary"));
        assert!(is_field("title") && is_field("summary") && is_field("authors"));
    }
}
