//! A chain of calls on a table, `df.query(…).groupby(…).agg(…)`, as steps that can be run one
//! after another, and which of them only make a new value. A step that may write a file, call a
//! function of the user or change the table in place says so: nothing runs it unasked.

use std::ops::Range;
use tree_sitter::{Node, Tree};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    /// The first step: an expression. The others: what follows the value of the step before,
    /// `.query("x > 1")` or `["name"]`, as it is written.
    pub code: String,
    pub range: Range<usize>,
    /// The method, or what is taken.
    pub name: String,
    /// Names given to the step as values: one that is a function of the user would be called.
    pub names: Vec<String>,
    pub why: Option<Why>,
}

/// Why a step is not run unasked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Why {
    /// A method or a function not known to only make a value.
    Calls(String),
    /// `inplace=True`.
    InPlace,
    /// `:=`, `await`, `yield`.
    Code,
}

/// More steps are not a chain somebody wrote.
const MAX_STEPS: usize = 200;

const MODULES: &[&str] = &["pd", "pandas", "np", "numpy"];
/// What is between a value and its methods, or takes an index.
const ACCESSORS: &[&str] = &["str", "dt", "cat", "sparse", "loc", "iloc", "at", "iat"];

/// Methods of tables, columns, groups and windows that return a new value and touch nothing else.
const METHODS: &[&str] = &[
    "abs", "add", "add_prefix", "add_suffix", "agg", "aggregate", "align", "all", "any", "apply", "applymap", "asfreq", "asof", "assign", "astype", "at_time",
    "autocorr", "between", "between_time", "bfill", "clip", "combine", "combine_first", "compare", "convert_dtypes", "copy", "corr", "corrwith", "count", "cov",
    "cumcount", "cummax", "cummin", "cumprod", "cumsum", "cut", "describe", "diff", "div", "divide", "dot", "drop", "drop_duplicates", "droplevel", "dropna",
    "duplicated", "eq", "equals", "eval", "ewm", "expanding", "explode", "factorize", "ffill", "fillna", "filter", "first", "first_valid_index", "floordiv", "ge",
    "get_group", "groupby", "gt", "head", "idxmax", "idxmin", "infer_objects", "interpolate", "isin", "isna", "isnull", "join", "kurt", "last",
    "last_valid_index", "le", "lt", "mad", "map", "mask", "max", "mean", "median", "melt", "memory_usage", "merge", "min", "mod", "mode", "mul", "multiply", "ne",
    "ngroup", "nlargest", "notna", "notnull", "nsmallest", "nth", "nunique", "ohlc", "pct_change", "pipe", "pivot", "pivot_table", "pow", "prod", "product",
    "quantile", "query", "radd", "rank", "rdiv", "reindex", "reindex_like", "rename", "rename_axis", "reorder_levels", "repeat", "replace", "resample",
    "reset_index", "rmul", "rolling", "round", "rsub", "searchsorted", "select_dtypes", "sem", "set_axis", "set_index", "shift", "size", "skew", "sort_index",
    "sort_values", "squeeze", "stack", "std", "sub", "subtract", "sum", "swapaxes", "swaplevel", "tail", "take", "to_frame", "to_list", "to_numpy",
    "to_period", "to_timestamp", "tolist", "transform", "transpose", "truediv", "truncate", "tz_convert", "tz_localize", "unique", "unstack", "value_counts",
    "var", "where", "xs", // `str`, `dt`, `cat` and texts, dates and dictionaries among the arguments
    "add_categories", "as_ordered", "as_unordered", "capitalize", "casefold", "ceil", "center", "contains", "date", "day_name", "encode", "decode", "endswith",
    "extract", "extractall", "find", "findall", "floor", "format", "fullmatch", "get", "get_dummies", "isalnum", "isalpha", "isdecimal", "isdigit", "islower",
    "isnumeric", "isocalendar", "isoformat", "isspace", "istitle", "isupper", "items", "keys", "len", "ljust", "lower", "lstrip", "match", "month_name", "normalize",
    "pad", "partition", "remove_categories", "remove_unused_categories", "removeprefix", "removesuffix", "rename_categories", "reorder_categories", "rfind",
    "rjust", "rpartition", "rsplit", "rstrip", "set_categories", "slice", "split", "startswith", "strftime", "strip", "swapcase", "title", "total_seconds",
    "translate", "upper", "values", "wrap", "zfill",
];

/// Names that texts, dictionaries, sets and Django's querysets have too: alone they do not make a
/// chain one of a table.
const COMMON: &[&str] = &[
    "add", "aggregate", "all", "any", "copy", "count", "date", "decode", "encode", "endswith", "filter", "find", "first", "format", "get", "isoformat", "items",
    "join", "keys", "last", "lower", "lstrip", "partition", "removeprefix", "removesuffix", "replace", "rsplit", "rstrip", "split", "startswith", "strftime", "strip",
    "title", "translate", "upper", "values", "zfill",
];

/// Functions of pandas and numpy that make a value or read a file.
const FUNCTIONS: &[&str] = &[
    "DataFrame", "Series", "Index", "MultiIndex", "Timestamp", "Timedelta", "Period", "DateOffset", "Grouper", "NamedAgg", "Categorical", "concat", "cut", "qcut",
    "crosstab", "date_range", "period_range", "timedelta_range", "bdate_range", "get_dummies", "isna", "isnull", "notna", "notnull", "melt", "merge", "merge_asof",
    "merge_ordered", "pivot", "pivot_table", "to_datetime", "to_numeric", "to_timedelta", "unique", "value_counts", "wide_to_long", "read_csv", "read_table",
    "read_fwf", "read_json", "read_excel", "read_parquet", "read_feather", "read_orc", "read_html", "read_xml", "from_dict", "from_records", "from_tuples",
    "from_product", "from_arrays", "abs", "arange", "array", "asarray", "ceil", "clip", "exp", "expm1", "floor", "inf", "isfinite", "isinf", "isnan", "linspace",
    "log", "log10", "log1p", "log2", "max", "maximum", "mean", "median", "min", "minimum", "nan", "nanmax", "nanmean", "nanmin", "nansum", "ones", "percentile",
    "power", "quantile", "round", "select", "sign", "sqrt", "square", "std", "sum", "var", "where", "zeros",
];

const BUILTINS: &[&str] = &[
    "abs", "all", "any", "bool", "bytes", "dict", "divmod", "enumerate", "float", "frozenset", "int", "isinstance", "len", "list", "max", "min", "ord", "chr", "pow",
    "range", "repr", "reversed", "round", "set", "slice", "sorted", "str", "sum", "tuple", "type", "zip",
];

fn src<'a>(n: Node, text: &'a str) -> &'a str {
    text.get(n.byte_range()).unwrap_or("")
}

/// The value a call, an attribute or an index is of.
fn before(n: Node) -> Option<Node> {
    n.child_by_field_name(match n.kind() {
        "call" => "function",
        "attribute" => "object",
        "subscript" => "value",
        _ => return None,
    })
}

/// The steps of the chain at `at` in Python text: the innermost one around it, else that of the
/// statement it is in. None: no chain of a table there.
pub fn at(tree: &Tree, text: &str, at: Range<usize>) -> Option<Vec<Step>> {
    let found = around(tree, text, at.clone());
    // Right after the chain's end the caret belongs to it too.
    let last = text.get(..at.start)?.chars().next_back().filter(|c| at.is_empty() && !c.is_whitespace());
    found.or_else(|| around(tree, text, at.start - last?.len_utf8()..at.start))
}

fn around(tree: &Tree, text: &str, at: Range<usize>) -> Option<Vec<Step>> {
    let start = tree.root_node().descendant_for_byte_range(at.start, at.end)?;
    let mut node = Some(start);
    let mut statement = None;
    while let Some(n) = node {
        let top = !n.parent().is_some_and(|p| before(p) == Some(n));
        if top && before(n).is_some() {
            if let Some(s) = steps(n, text) {
                return Some(s);
            }
        }
        if matches!(n.kind(), "expression_statement" | "return_statement") {
            statement = Some(n);
            break;
        }
        if matches!(n.kind(), "block" | "module") {
            break;
        }
        node = n.parent();
    }
    // The caret is before the chain: `x = ` or an opening bracket.
    let mut n = statement?.named_child(0)?;
    loop {
        n = match n.kind() {
            "assignment" | "augmented_assignment" => n.child_by_field_name("right")?,
            "parenthesized_expression" => n.named_child(0)?,
            _ => return steps(n, text),
        }
    }
}

fn steps(top: Node, text: &str) -> Option<Vec<Step>> {
    let mut spine = vec![top];
    while let Some(b) = before(spine[spine.len() - 1]) {
        spine.push(b);
    }
    spine.reverse();
    // What each step ends with.
    let mut ends: Vec<usize> = Vec::new();
    let mut root = 0;
    let attr = |i: usize| -> Option<&str> { spine.get(i).filter(|n| n.kind() == "attribute")?.child_by_field_name("attribute").map(|a| src(a, text)) };
    let module = MODULES.contains(&src(spine[0], text));
    if module {
        // `pd.read_csv(…)` is where the chain begins.
        root = spine.iter().position(|n| n.kind() == "call").unwrap_or(0);
    } else {
        while root + 1 < spine.len() {
            let next = &spine[root + 1];
            let taken = match next.kind() {
                // `load(x)`: a function, not a method of the value before.
                "call" => root == 0,
                "attribute" => attr(root + 1).is_some_and(|a| !ACCESSORS.contains(&a)) && spine.get(root + 2).is_none_or(|n| n.kind() == "attribute"),
                _ => false,
            };
            if !taken {
                break;
            }
            root += 1;
        }
    }
    ends.push(root);
    let mut i = root + 1;
    while i < spine.len() {
        // `.T` is a step, `.str` belongs to what follows.
        let own = matches!(spine[i].kind(), "call" | "subscript") || attr(i).is_some_and(|a| !ACCESSORS.contains(&a)) && spine.get(i + 1).is_none_or(|n| n.kind() == "attribute");
        if own || i + 1 == spine.len() {
            ends.push(i);
        }
        i += 1;
    }
    if ends.len() < 2 || ends.len() > MAX_STEPS {
        return None;
    }
    let known = |n: &Node| n.kind() == "subscript" || n.kind() == "call" && before(*n).and_then(|f| f.child_by_field_name("attribute")).is_some_and(|a| METHODS.contains(&src(a, text)) && !COMMON.contains(&src(a, text)));
    if !module && !ends[1..].iter().any(|&e| known(&spine[e])) {
        return None;
    }
    let mut out = Vec::new();
    let mut from = top.start_byte();
    for (k, &e) in ends.iter().enumerate() {
        let n = spine[e];
        let range = from..n.end_byte();
        from = n.end_byte();
        let mut step = Step { code: text.get(range.clone())?.to_string(), range, name: String::new(), names: Vec::new(), why: None };
        let first = ends.get(k.wrapping_sub(1)).map_or(0, |p| p + 1);
        step.name = match n.kind() {
            "call" => src(before(n)?, text).rsplit('.').next().unwrap_or_default().trim().to_string(),
            "attribute" if k > 0 => attr(e).unwrap_or_default().to_string(),
            _ => step.code.trim().to_string(),
        };
        if k == 0 && spine[0].kind() != "identifier" {
            look(spine[0], text, &mut step);
        }
        for n in &spine[first..=e] {
            match n.kind() {
                "call" => {
                    let f = before(*n)?;
                    judge(f, text, k == 0 && module, &mut step);
                    if let Some(a) = n.child_by_field_name("arguments") {
                        look(a, text, &mut step);
                    }
                }
                "subscript" => {
                    let mut w = n.walk();
                    for i in n.children_by_field_name("subscript", &mut w) {
                        look(i, text, &mut step);
                    }
                }
                _ => {}
            }
        }
        out.push(step);
    }
    Some(out)
}

fn judge(f: Node, text: &str, of_module: bool, step: &mut Step) {
    let name = src(f, text);
    let ok = match f.kind() {
        "identifier" => BUILTINS.contains(&name),
        "attribute" => {
            let last = f.child_by_field_name("attribute").map_or("", |a| src(a, text));
            let root = name.split('.').next().unwrap_or_default().trim();
            // `np.random.shuffle` is not a function of the list.
            if of_module || MODULES.contains(&root) {
                FUNCTIONS.contains(&last) && !name.contains("random")
            } else {
                METHODS.contains(&last)
            }
        }
        _ => false,
    };
    if !ok {
        let short = name.rsplit('.').next().unwrap_or(name).trim();
        step.why.get_or_insert(Why::Calls(short.chars().take(60).collect()));
    }
}

/// Goes over the arguments of a step: what they call, and what is given by name.
fn look(top: Node, text: &str, step: &mut Step) {
    let mut todo = vec![top];
    while let Some(n) = todo.pop() {
        match n.kind() {
            "named_expression" | "await" | "yield" => {
                step.why.get_or_insert(Why::Code);
            }
            "call" => {
                if let Some(f) = n.child_by_field_name("function") {
                    judge(f, text, false, step);
                    // `d.x.sum()`: `d.x` may be a call too.
                    todo.extend(before(f));
                }
                todo.extend(n.child_by_field_name("arguments"));
                continue;
            }
            "keyword_argument" => {
                let name = n.child_by_field_name("name").map_or("", |a| src(a, text));
                let Some(v) = n.child_by_field_name("value") else { continue };
                if name == "inplace" && src(v, text) != "False" {
                    step.why.get_or_insert(Why::InPlace);
                }
                todo.push(v);
                continue;
            }
            "identifier" | "attribute" => {
                let name = src(n, text);
                if name.split('.').all(|p| p.chars().all(|c| c.is_alphanumeric() || c == '_')) {
                    if !step.names.iter().any(|s| s == name) {
                        step.names.push(name.to_string());
                    }
                    continue;
                }
            }
            "lambda" => {
                todo.extend(n.child_by_field_name("body"));
                continue;
            }
            "string" => {
                let s = src(n, text);
                // `query("@f(x) > 1")` calls `f`, `apply("to_csv")` a method.
                let called = s.match_indices('@').find_map(|(i, _)| {
                    let rest = &s[i + 1..];
                    let end = rest.find(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | '.'))).unwrap_or(rest.len());
                    (end > 0 && rest[end..].trim_start().starts_with('(')).then(|| rest[..end].to_string())
                });
                let method = s.trim_matches(['"', '\'']);
                let called = called.or_else(|| (method.starts_with("to_") && matches!(step.name.as_str(), "apply" | "agg" | "aggregate" | "transform" | "pipe") && !METHODS.contains(&method)).then(|| method.to_string()));
                if let (Some(f), None) = (called, &step.why) {
                    step.why = Some(Why::Calls(f));
                }
            }
            _ => {}
        }
        let mut w = n.walk();
        todo.extend(n.named_children(&mut w));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{parse_full, Lang};

    fn of(text: &str) -> Option<Vec<Step>> {
        let i = text.find('|').unwrap_or(0);
        let text = text.replacen('|', "", 1);
        at(&parse_full(Lang::Python, &text, None).unwrap(), &text, i..i)
    }

    fn codes(text: &str) -> Vec<String> {
        of(text).unwrap_or_default().into_iter().map(|s| s.code).collect()
    }

    fn whys(text: &str) -> Vec<Option<Why>> {
        of(text).unwrap().into_iter().map(|s| s.why).collect()
    }

    #[test]
    fn steps_of_a_chain() {
        assert_eq!(codes("x = df.query('a > 1').gro|upby('b')['c'].agg('sum')"), ["df", ".query('a > 1')", ".groupby('b')", "['c']", ".agg('sum')"]);
        assert_eq!(codes("|out = (\n    self.sales  # all\n    .query('a')\n    .T\n)"), ["self.sales", "  # all\n    .query('a')", "\n    .T"]);
        assert_eq!(codes("pd.read_csv('a.csv')|.head()"), ["pd.read_csv('a.csv')", ".head()"]);
        assert_eq!(codes("df.name.str.lower()|.unique()"), ["df.name", ".str.lower()", ".unique()"]);
        assert_eq!(codes("df.loc[df.a > 1, 'b'].sum()|"), ["df", ".loc[df.a > 1, 'b']", ".sum()"]);
        assert_eq!(codes("load('ж').dropna()|"), ["load('ж')", ".dropna()"]);
        // The innermost chain, and the outer one from outside of it.
        assert_eq!(codes("a.merge(b.dro|pna().head(), on='x').head()"), ["b", ".dropna()", ".head()"]);
        assert_eq!(codes("a.mer|ge(b.dropna().head(), on='x').head()").len(), 3);
        for no in ["x = 1|", "print(a)|", "os.path.join(a)|.foo()", "", "app.run()|", "a.objects.filter(x=1).first()|", "', '.join(x).split()|"] {
            assert_eq!(of(no), None, "{no}");
        }
    }

    #[test]
    fn what_is_not_run_unasked() {
        let calls = |s: &str| Some(Why::Calls(s.into()));
        assert_eq!(whys("df.dropna()|.to_csv('x.csv')"), [None, None, calls("to_csv")]);
        assert_eq!(whys("df.drop(columns='a', inplace=True)|.head()"), [None, Some(Why::InPlace), None]);
        assert_eq!(whys("df.drop(columns='a', inplace=False)|"), [None, None]);
        assert_eq!(whys("df.assign(a=lambda d: d.x.fillna(0) + len(d))|"), [None, None]);
        assert_eq!(whys("df.assign(a=lambda d: send(d))|"), [None, calls("send")]);
        assert_eq!(whys("df.pipe(lambda d: d.to_sql('t', c))|"), [None, calls("to_sql")]);
        assert_eq!(whys("df.query('@check(a)')|"), [None, calls("check")]);
        assert_eq!(whys("df.query('a > @limit')|"), [None, None]);
        assert_eq!(whys("df.head(n := 3)|"), [None, Some(Why::Code)]);
        assert_eq!(whys("load(1).head()|"), [calls("load"), None]);
        assert_eq!(whys("df.head(np.random.randint(3))|"), [None, calls("randint")]);
        assert_eq!(whys("df[f'{pop()}']|.head()"), [None, calls("pop"), None]);
        assert_eq!(of("df.apply(clean, axis=1).agg({'a': np.sum})|").unwrap().iter().map(|s| s.names.join(",")).collect::<Vec<_>>(), ["", "clean", "np.sum"]);
    }

    #[test]
    fn a_very_long_chain() {
        assert_eq!(of(&format!("df{}|", ".head()".repeat(5000))), None);
    }
}
