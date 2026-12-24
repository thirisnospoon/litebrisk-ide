use super::*;

fn tree(text: &str) -> Tree {
    crate::parse_full(crate::Lang::Python, text, None).unwrap()
}

fn found<'a>(pattern: &str, conditions: &str, text: &'a str) -> Vec<&'a str> {
    let p = Pattern::new(pattern, conditions).unwrap();
    let hits = p.find(&tree(text), text, 1000);
    assert!(hits.is_empty() || p.may_match(text.as_bytes()), "the quick check agrees");
    hits.into_iter().map(|r| &text[r]).collect()
}

fn replaced(pattern: &str, with: &str, text: &str) -> (String, Vec<Left>) {
    let p = Pattern::new(pattern, "").unwrap();
    let w = p.rewrite(&tree(text), text, &Replacement::new(with, &p).unwrap(), |_| true);
    (w.apply(text), w.left.into_iter().map(|l| l.1).collect())
}

fn new(pattern: &str, with: &str, text: &str) -> String {
    let (out, left) = replaced(pattern, with, text);
    assert_eq!(left, [], "{text}");
    out
}

fn error(pattern: &str) -> PatternError {
    Pattern::new(pattern, "").err().unwrap()
}

#[test]
fn one_placeholder_is_one_argument() {
    let t = "open(a)\nopen( 'x' )\nopen(a, b)\nopen(*a)\nopen(file=a)\nx.open(a)\nopen(f(1)[2],)\nreopen(a)\n# open(a)\ns = 'open(a)'\n";
    assert_eq!(found("open($path$)", "", t), ["open(a)", "open( 'x' )", "open(f(1)[2],)"]);
    assert_eq!(found("open($args*$)", "", "open()\nopen(a, *b, c=1)\n"), ["open()", "open(a, *b, c=1)"]);
    assert_eq!(found("open($args+$)", "", "open()\nopen(a, *b, c=1)\n"), ["open(a, *b, c=1)"]);
    assert_eq!(found("f($a$, $rest*$, k=$v$)", "", "f(1, k=2)\nf(1, 2, 3, k=4)\nf(1, 2)\n"), ["f(1, k=2)", "f(1, 2, 3, k=4)"]);
    // A generator without brackets of its own.
    assert_eq!(found("sum($x$)", "", "sum(a for a in b)\n"), ["sum(a for a in b)"]);
}

#[test]
fn structure_and_not_text() {
    assert_eq!(found("$x$ == None", "", "if a.b==None: pass\nNone == a\nx = (a\n  == None)\n"), ["a.b==None", "a\n  == None"]);
    assert_eq!(found("d['key']", "", "d[\"key\"]\nd['other']\nd[r'key']\nd[u'key']\n"), ["d[\"key\"]", "d[u'key']"]);
    assert_eq!(found("$a$ + $b$", "", "x - y\nx + y + z\n"), ["x + y + z", "x + y"]);
    assert_eq!(found("$x$ = $x$", "", "a.b = a . b\na = b\n"), ["a.b = a . b"]);
    assert_eq!(found("$_$ = $_$", "", "a = b\n"), ["a = b"]);
    assert_eq!(found("import $m$", "", "import os\nimport os.path\nimport a, b\nfrom os import x\n"), ["import os", "import os.path"]);
    assert_eq!(found("with $x$: $body+$", "", "with a:\n  b\n  c\nasync def f():\n  async with a: b\n"), ["with a:\n  b\n  c"]);
    assert_eq!(found("$x$[0]", "", "a[0]\na[0,]\na[1]\n"), ["a[0]"]);
    assert_eq!(found("f'{$x$}'", "", "f\"{a}\"\nf'{a} '\nf'{a!r}'\n"), ["f\"{a}\""]);
    assert_eq!(found("ім_я($ї$)", "", "ім_я('ґ')\n"), ["ім_я('ґ')"]);
}

#[test]
fn definitions_and_blocks() {
    let t = "def f(a, b=[], *c):\n    # why\n    return a\n\n\nasync def g(x=[]): ...\n\n\ndef h(x): ...\n";
    assert_eq!(found("def $f$($before*$, $p$=[], $after*$):\n    $body+$", "", t), ["def f(a, b=[], *c):\n    # why\n    return a"]);
    let t = "try:\n    a()\nexcept E:\n    pass\ntry:\n    b()\n    c()\nexcept (E, F):\n    pass\ntry:\n    d()\nexcept E:\n    raise\n";
    assert_eq!(found("try:\n    $body+$\nexcept $e$:\n    pass", "", t).len(), 2);
    // Statements in a row, anywhere in a block; matches do not share statements.
    let t = "def f():\n    lock.acquire()\n    a()\n    b()\n    lock.release()\n    c()\nx = 1\nx = 1\nx = 1\n";
    assert_eq!(found("$l$.acquire()\n$body*$\n$l$.release()", "", t), ["lock.acquire()\n    a()\n    b()\n    lock.release()"]);
    assert_eq!(found("$x$ = $y$\n$x$ = $y$", "", t), ["x = 1\nx = 1"]);
}

#[test]
fn conditions() {
    let t = "f = open(a)\nwith open(b) as f:\n    open(c)\nfor x in y:\n    def g():\n        return open(d)\n    open(e)\n";
    assert_eq!(found("open($p$)", "not inside with", t), ["open(a)", "open(d)", "open(e)"]);
    assert_eq!(found("open($p$)", "not inside with header", t), ["open(a)", "open(c)", "open(d)", "open(e)"]);
    assert_eq!(found("open($p$)", "inside loop", t), ["open(e)"]);
    assert_eq!(found("open($p$)", "inside def, with", t), ["open(b)", "open(c)", "open(d)"]);
    assert_eq!(found("open($p$)", "# only these\n$p$ matches ^[ab]$\n\n$p$ not matches b", t), ["open(a)"]);
    let t = "f('a')\nf(a)\nf(1, b())\nf(a, c())\n";
    assert_eq!(found("f($x$)", "$x$ is string", t), ["f('a')"]);
    assert_eq!(found("f($x$)", "$x$ is not constant", t), ["f(a)"]);
    assert_eq!(found("f($x$, $y$)", "$x$ is name, call\n$y$ is call", t), ["f(a, c())"]);
}

#[test]
fn what_is_refused() {
    use PatternError::*;
    assert_eq!(error("  \n"), Empty);
    assert_eq!(error("$x$"), TooBroad);
    assert_eq!(error("$x$\n$y$"), TooBroad);
    assert_eq!(error("# only a comment"), Empty);
    assert_eq!(error("open($path$"), Syntax(1));
    assert_eq!(error("a = 1\nb ="), Syntax(2));
    assert_eq!(error("open(\"$path$\")"), InString("path".into()));
    assert_eq!(error("f($x$, $x*$)"), Mixed("x".into()));
    assert_eq!(error("f($a*$, 1, $b*$, 2, $c*$)"), TooManyLists);
    assert_eq!(error(&"(".repeat(5000)), TooLong);
    let bad = |c: &str| Pattern::new("f($x$)", c).err().unwrap();
    assert_eq!(bad("$y$ is name"), Unknown("y".into()));
    for c in ["inside nothing", "$x$ is", "$x$ is odd", "$x$ matches (", "$x$", "with", "$ matches x"] {
        assert!(matches!(bad(c), Condition(_)), "{c}");
    }
    let p = Pattern::new("f($x$)", "").unwrap();
    assert_eq!(Replacement::new("g($z$)", &p).err(), Some(Unknown("z".into())));
    assert_eq!(Replacement::new("g(", &p).err(), Some(Syntax(1)));
    // A dollar that is no placeholder is an error of Python, not of ours.
    assert_eq!(error("a $ b"), Syntax(1));
    assert_eq!(found("f('$5')", "", "f('$5')\n"), ["f('$5')"]);
}

#[test]
fn brackets_where_they_are_needed() {
    let eq = |a: &str, b: &str| assert_eq!(new("$x$ == None", "$x$ is None", a), b);
    eq("a.b  ==  None  # why\n", "a.b is None  # why\n");
    eq("a or b == None\n", "a or b is None\n");
    let not = |a: &str, b: &str| assert_eq!(new("len($x$) == 0", "not $x$", a), b);
    not("len(a) == 0\n", "not a\n");
    not("len(a or b) == 0\n", "not (a or b)\n");
    not("(len(a) == 0) + 1\n", "(not a) + 1\n");
    not("len(a) == 0 and b\n", "not a and b\n");
    assert_eq!(new("mul($a$, $b$)", "$a$ * $b$", "mul(a + 1, b * c)\nmul(-a, b)\nmul(a * b, c)\n2 ** mul(a, b)\nmul(a, b).x\n"), "(a + 1) * (b * c)\n-a * b\na * b * c\n2 ** (a * b)\n(a * b).x\n");
    assert_eq!(new("pow($a$, $b$)", "$a$ ** $b$", "pow(-1, -2)\npow(a ** b, c ** d)\n"), "(-1) ** -2\n(a ** b) ** c ** d\n");
    assert_eq!(new("str($x$)", "$x$.name", "str(1)\nstr(a if b else c)\nstr('a' 'b')\nstr(lambda: 0)\nstr(await x)\n"), "(1).name\n(a if b else c).name\n'a' 'b'.name\n(lambda: 0).name\n(await x).name\n");
    assert_eq!(new("f($x$)", "$x$", "f(a, )\nf(a or b) and c\nx = f((yield))\n"), "a\n(a or b) and c\nx = (yield)\n");
    // A line that ends where only the call's own brackets allowed it.
    assert_eq!(new("f($x$)", "$x$", "x = f(\n    a\n    + b\n)\ny = [f(a\n  + b)]\n"), "x = (a\n    + b)\ny = [a\n  + b]\n");
    assert_eq!(new("f($x$)", "g($x$)", "f(\n    a  # kept?\n    + b)\n"), "g(a  # kept?\n    + b)\n");
}

#[test]
fn lists_that_come_out_empty() {
    let log = |t: &str| new("print($a*$)", "log(1, $a$, end='')", t);
    assert_eq!(log("print()\nprint(x, *y)\n"), "log(1, end='')\nlog(1, x, *y, end='')\n");
    assert_eq!(new("f($a*$)", "g($a*$)", "f()\n"), "g()\n");
    assert_eq!(new("f($a*$)", "g(1, $a*$)", "f()\n"), "g(1)\n");
    assert_eq!(new("f($a*$, 1, $b*$)", "g($a*$, $b*$)", "f(1)\nf(1, 2)\nf(0, 1)\n"), "g()\ng(2)\ng(0)\n");
    assert_eq!(new("a()\n$x*$\nb()", "with c:\n    $x*$", "a()\nb()\n"), "with c:\n    pass\n");
    assert_eq!(new("a()\n$x*$\nb()", "with c:\n    $x*$\n    d()", "a()\nb()\n"), "with c:\n    d()\n");
    assert_eq!(new("a()\n$x*$\nb()", "with c:\n    d()\n    $x*$", "a()\nb()\nz\n"), "with c:\n    d()\nz\n");
}

#[test]
fn statements_keep_their_look() {
    let t = "class A:\n\tdef f(self):\n\t\ttry:\n\t\t\ta()  # one\n\n\t\t\tif b:\n\t\t\t\ts = '''x\n\t\t\ty'''\n\t\texcept E:\n\t\t\tpass\n\t\treturn 1\n";
    let out = "class A:\n\tdef f(self):\n\t\twith suppress(E):\n\t\t\ta()  # one\n\n\t\t\tif b:\n\t\t\t\ts = '''x\n\t\t\ty'''\n\t\treturn 1\n";
    assert_eq!(new("try:\n    $body+$\nexcept $e$:\n    pass", "with suppress($e$):\n    $body+$", t), out);
    // One level less, with the string left as it is.
    let t = "def f():\r\n  if True:\r\n    a = '''\r\n    x'''\r\n    if b:\r\n      c\r\n  d\r\n";
    assert_eq!(new("if True:\n    $body+$", "$body+$", t), "def f():\r\n  a = '''\r\n    x'''\r\n  if b:\r\n    c\r\n  d\r\n");
    // One level more, in steps of the file.
    let t = "def f():\n  f = open(p)\n  if f:\n    read(f)\n  f.close()\n";
    assert_eq!(new("$f$ = open($p$)\n$body+$\n$f$.close()", "with open($p$) as $f$:\n    $body+$", t), "def f():\n  with open(p) as f:\n    if f:\n      read(f)\n");
    assert_eq!(new("print($x$)", "if DEBUG:\n    print($x$)", "a\nprint(1)  # c\n"), "a\nif DEBUG:\n    print(1)  # c\n");
}

#[test]
fn matches_inside_matches() {
    assert_eq!(new("f($x$)", "g($x$)", "f(f(f(1)) + f(2))\n"), "g(g(g(1)) + g(2))\n");
    assert_eq!(new("$a$ + $b$", "add($a$, $b$)", "a + b + c\n"), "add(add(a, b), c)\n");
    let t = "if a:\n    if a:\n        b\n";
    assert_eq!(new("if a:\n    $x+$", "while c:\n    $x+$", t), "while c:\n    while c:\n        b\n");
}

#[test]
fn deleting() {
    assert_eq!(new("print($x*$)", "", "a\nprint(1)\nb\n"), "a\nb\n");
    assert_eq!(new("print($x*$)", "", "def f():\n    print(1)\n    print(2)\n"), "def f():\n    pass\n");
    assert_eq!(new("print($x*$)", "", "def f():\n    print(1)\n    return 2\n"), "def f():\n    return 2\n");
    assert_eq!(replaced("print($x*$)", "", "x = print(1)\nif a: print(2)\n").1, [Left::Expression, Left::NotAlone]);
}

#[test]
fn what_is_left_alone() {
    let t = "x = f(1)\nf(2)\na; f(3)\nif b: f(4)\n";
    assert_eq!(replaced("f($x$)", "with c:\n    f($x$)", t), ("x = f(1)\nwith c:\n    f(2)\na; f(3)\nif b: f(4)\n".into(), vec![Left::Expression, Left::NotAlone, Left::NotAlone]));
    let t = "f(  # lost\n  1)\nf(1)\n";
    assert_eq!(replaced("f($x$)", "g($x$)", t), ("f(  # lost\n  1)\ng(1)\n".into(), vec![Left::Comment]));
    // What is inside a match that stays is still replaced.
    assert_eq!(replaced("f($x$)", "g($x$)", "f(  # lost\n  f(1))\n"), ("f(  # lost\n  g(1))\n".into(), vec![Left::Comment]));
    assert_eq!(replaced("f($x$)", "g($x$)", "f(1)\ndef (:\n"), ("f(1)\ndef (:\n".into(), vec![Left::Broken]));
    assert_eq!(replaced("f($x$)", "d[\"k\"]", "f\"{f(1)}\"\n").1, [Left::WouldBreak]);
}

#[test]
fn only_the_chosen_ones() {
    let t = "f(1)\nf(2)\nf(3)\n";
    let p = Pattern::new("f($x$)", "").unwrap();
    let r = Replacement::new("g($x$)", &p).unwrap();
    let w = p.rewrite(&tree(t), t, &r, |r| r.start == 5);
    assert_eq!((w.apply(t).as_str(), w.done), ("f(1)\ng(2)\nf(3)\n", 1));
    assert_eq!(p.find(&tree(t), t, 2).len(), 2);
}

#[test]
fn unusual_files() {
    for t in ["", "\n", "f(", "\0", "f(f(f(", "def", "'''", "\u{feff}f(1)\n", "f(1", "ї = 'ї\n"] {
        let p = Pattern::new("f($x*$)", "not inside with").unwrap();
        let tr = tree(t);
        p.find(&tr, t, 10);
        p.rewrite(&tr, t, &Replacement::new("g($x*$)", &p).unwrap(), |_| true);
    }
    assert_eq!(found("f($x$)", "", "\u{feff}f(1)\n"), ["f(1)"]);
    // Deep nesting and long lists cost no stack and no minutes.
    let deep = format!("x = {}1{}\n", "f(".repeat(150), ")".repeat(150));
    assert_eq!(found("f($x$)", "", &deep).len(), 150);
    assert_eq!(new("f($x$)", "g($x$)", &deep), deep.replace('f', "g"));
    let sum = format!("x = {}1\n", "a + ".repeat(20_000));
    assert_eq!(found("$x$ + 1", "", &sum).len(), 1);
    let long = format!("f({})\n", "1, ".repeat(20_000));
    assert!(found("f($a*$, 2, $b*$, 3)", "", &long).is_empty());
}
