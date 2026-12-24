//! Django REST Framework, from the source: the addresses of `DefaultRouter` and
//! `SimpleRouter`, and the methods a view answers.

use crate::classes::{Found, PyFile, Sources};
use crate::scan::{pos, url_path};
use crate::{ts, Framework, Loc, Route};
use std::path::Path;
use std::rc::Rc;
use tree_sitter::Node;

/// `router = DefaultRouter(trailing_slash=False)`.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Router {
    slash: bool,
    /// It has a page with its addresses at its root.
    root: bool,
}

/// `router.register(r"items", views.ItemViewSet, basename="item")`.
#[derive(Clone, Debug)]
pub(crate) struct Register {
    pub router: String,
    prefix: String,
    viewset: String,
    basename: Option<String>,
    at: (usize, usize),
}

impl Router {
    /// The router a call makes.
    pub fn of(call: Node, s: &str) -> Option<Router> {
        let root = match ts::call_name(call, s)? {
            "DefaultRouter" => true,
            "SimpleRouter" => false,
            _ => return None,
        };
        let (_, kw) = ts::args(call);
        let off = |k: &str| ts::kwarg(&kw, k, s).is_some_and(|v| v.kind() == "false");
        Some(Router { slash: !off("trailing_slash"), root: root && !off("include_root_view") })
    }
}

impl Register {
    pub fn of(call: Node, s: &str) -> Option<Register> {
        if ts::call_name(call, s) != Some("register") {
            return None;
        }
        let router = call.child_by_field_name("function")?.child_by_field_name("object").filter(|o| o.kind() == "identifier")?;
        let (args, kw) = ts::args(call);
        let arg = |i: usize, k: &str| args.get(i).copied().or_else(|| ts::kwarg(&kw, k, s));
        Some(Register {
            router: ts::text(router, s).into(),
            prefix: ts::string_value(arg(0, "prefix")?, s)?,
            viewset: ts::text(arg(1, "viewset")?, s).into(),
            basename: arg(2, "basename").and_then(|v| ts::string_value(v, s)),
            at: pos(s, call),
        })
    }
}

/// What a viewset does with its list and with one item, by its actions.
const LIST: &[(&str, &str)] = &[("list", "GET"), ("create", "POST")];
const ITEM: &[(&str, &str)] = &[("retrieve", "GET"), ("update", "PUT"), ("partial_update", "PATCH"), ("destroy", "DELETE")];

/// The actions of the framework's own bases.
fn actions_of(base: &str) -> &'static [&'static str] {
    match base {
        "ModelViewSet" => &["list", "create", "retrieve", "update", "partial_update", "destroy"],
        "ReadOnlyModelViewSet" => &["list", "retrieve"],
        "ListModelMixin" => &["list"],
        "CreateModelMixin" => &["create"],
        "RetrieveModelMixin" => &["retrieve"],
        "UpdateModelMixin" => &["update", "partial_update"],
        "DestroyModelMixin" => &["destroy"],
        _ => &[],
    }
}

/// The value of an attribute in the class or the nearest of its bases.
fn attribute(family: &[Found], name: &str) -> Option<String> {
    family.iter().find_map(|f| f.class().value(name).map(str::to_string))
}

fn text_attribute(family: &[Found], name: &str) -> Option<String> {
    ts::literal_string(&attribute(family, name)?)
}

/// `http_method_names`, when the project's classes set it.
fn allowed_methods(family: &[Found]) -> Option<Vec<String>> {
    let names = ts::expression(&attribute(family, "http_method_names")?, ts::string_list)?;
    Some(names.iter().map(|m| m.to_ascii_uppercase()).collect())
}

/// `@action(detail=True, methods=["post"], url_path="buy", url_name="buy")`.
struct Extra {
    func: String,
    detail: bool,
    methods: Vec<String>,
    path: String,
    name: String,
    at: Loc,
}

fn extra_actions(family: &[Found]) -> Vec<Extra> {
    let mut out: Vec<Extra> = Vec::new();
    let mut seen: Vec<&str> = Vec::new();
    for f in family {
        for d in &f.class().defs {
            if seen.contains(&d.name.as_str()) {
                continue;
            }
            seen.push(&d.name);
            let Some(text) = d.decorators.iter().find(|t| t.split('(').next().is_some_and(|n| n.rsplit('.').next() == Some("action"))) else { continue };
            let read = ts::expression(text, |call, s| {
                let (args, kw) = ts::args(call);
                let arg = |i: usize, k: &str| args.get(i).copied().or_else(|| ts::kwarg(&kw, k, s));
                let string = |i: usize, k: &str| arg(i, k).and_then(|v| ts::string_value(v, s));
                let methods = arg(0, "methods").map(|v| ts::string_list(v, s)).unwrap_or_default();
                (arg(1, "detail").is_some_and(|v| v.kind() == "true"), methods, string(2, "url_path"), string(3, "url_name"))
            });
            let Some((detail, methods, path, name)) = read else { continue };
            let mut methods: Vec<String> = methods.iter().map(|m| m.to_ascii_uppercase()).collect();
            if methods.is_empty() {
                methods.push("GET".into());
            }
            out.push(Extra {
                func: d.name.clone(),
                detail,
                methods,
                path: path.unwrap_or_else(|| d.name.clone()),
                name: name.unwrap_or_else(|| d.name.replace('_', "-")),
                at: f.file.loc(d.at),
            });
        }
    }
    // `@buy.mapping.delete`: another method of the same address.
    for d in family.iter().flat_map(|f| &f.class().defs) {
        for text in &d.decorators {
            let Some((func, method)) = text.split_once(".mapping.") else { continue };
            let method = method.to_ascii_uppercase();
            if let Some(e) = out.iter_mut().find(|e| e.func == func).filter(|e| !e.methods.contains(&method)) {
                e.methods.push(method);
            }
        }
    }
    if let Some(allowed) = allowed_methods(family) {
        for e in &mut out {
            e.methods.retain(|m| allowed.contains(m));
        }
        // An address that answers nothing.
        out.retain(|e| !e.methods.is_empty());
    }
    out
}

/// The routes of one router under `prefix`; `registers` are the calls on it with the file each
/// is in, `ns` the namespace of their names.
pub(crate) fn router_routes(router: Router, registers: &[(Rc<PyFile>, &Register)], prefix: &str, ns: &str, made_at: Loc, sources: &mut Sources) -> Vec<Route> {
    let mut out = Vec::new();
    let named = |n: String| Some(if ns.is_empty() { n } else { format!("{ns}:{n}") });
    if router.root {
        out.push(Route {
            framework: Framework::Django,
            methods: vec!["GET".into()],
            path: url_path(prefix),
            name: named("api-root".into()),
            handler: "DefaultRouter".into(),
            at: made_at,
            handler_at: None,
        });
    }
    let slash = if router.slash { "/" } else { "" };
    for (file, r) in registers {
        let found = sources.class(file, &r.viewset);
        let (family, outside) = found.as_ref().map(|c| sources.family(c)).unwrap_or_default();
        let at = file.loc(r.at);
        let handler_at = found.as_ref().map(|f| f.file.loc(f.class().at));
        let basename = r.basename.clone().or_else(|| {
            // `queryset = Item.objects.all()`: the name of its model.
            let q = attribute(&family, "queryset")?;
            let model = q.split(".objects").next().filter(|m| m.len() < q.len())?;
            Some(model.rsplit('.').next()?.trim().to_lowercase())
        });
        let allowed = allowed_methods(&family);
        let has = |action: &str| family.iter().any(|f| f.class().defs.iter().any(|d| d.name == action)) || outside.iter().any(|b| actions_of(b).contains(&action));
        let may = |m: &str| allowed.as_ref().is_none_or(|a| a.iter().any(|x| x == m));
        let methods = |of: &[(&str, &str)]| -> Vec<String> { of.iter().filter(|(a, m)| has(a) && may(m)).map(|(_, m)| m.to_string()).collect() };
        let mut add = |path: String, methods: Vec<String>, name: &str, handler: String, handler_at: Option<Loc>| {
            out.push(Route {
                framework: Framework::Django,
                methods,
                path: url_path(&format!("{prefix}{path}{slash}")),
                name: basename.as_ref().and_then(|b| named(format!("{b}-{name}"))),
                handler,
                at: at.clone(),
                handler_at,
            });
        };
        let base = r.prefix.trim_matches('/');
        // A class that is not found still has an address.
        let list = methods(LIST);
        if !list.is_empty() || found.is_none() {
            add(base.into(), list, "list", r.viewset.clone(), handler_at.clone());
        }
        let key = text_attribute(&family, "lookup_url_kwarg").or_else(|| text_attribute(&family, "lookup_field")).unwrap_or_else(|| "pk".into());
        let extras = extra_actions(&family);
        let action = |e: &Extra| format!("{}.{}", r.viewset, e.func);
        for e in extras.iter().filter(|e| !e.detail) {
            add(format!("{base}/{}", e.path), e.methods.clone(), &e.name, action(e), Some(e.at.clone()));
        }
        let item = methods(ITEM);
        if !item.is_empty() {
            add(format!("{base}/<{key}>"), item, "detail", r.viewset.clone(), handler_at);
        }
        for e in extras.iter().filter(|e| e.detail) {
            add(format!("{base}/<{key}>/{}", e.path), e.methods.clone(), &e.name, action(e), Some(e.at.clone()));
        }
    }
    out
}

/// What the generic views answer.
fn methods_of(base: &str) -> &'static [&'static str] {
    match base {
        "ListAPIView" | "RetrieveAPIView" | "ListView" | "DetailView" | "TemplateView" | "ArchiveIndexView" => &["GET"],
        "CreateAPIView" => &["POST"],
        "DestroyAPIView" => &["DELETE"],
        "UpdateAPIView" => &["PUT", "PATCH"],
        "ListCreateAPIView" | "FormView" | "CreateView" | "UpdateView" | "DeleteView" => &["GET", "POST"],
        "RetrieveUpdateAPIView" => &["GET", "PUT", "PATCH"],
        "RetrieveDestroyAPIView" => &["GET", "DELETE"],
        "RetrieveUpdateDestroyAPIView" => &["GET", "PUT", "PATCH", "DELETE"],
        _ => &[],
    }
}

const ORDER: &[&str] = &["GET", "POST", "PUT", "PATCH", "DELETE"];

/// The methods in `ItemViewSet.as_view({"get": "list"})`.
pub(crate) fn mapped_methods(view: &str) -> Option<Vec<String>> {
    ts::expression(view, |call, s| {
        if call.kind() != "call" || ts::call_name(call, s) != Some("as_view") {
            return None;
        }
        let (args, kw) = ts::args(call);
        let map = args.first().copied().or_else(|| ts::kwarg(&kw, "actions", s)).filter(|m| m.kind() == "dictionary")?;
        let mut c = map.walk();
        let keys = map.named_children(&mut c).filter_map(|p| ts::string_value(p.child_by_field_name("key")?, s));
        Some(keys.map(|m| m.to_ascii_uppercase()).collect())
    })
    .flatten()
}

/// The methods the view `name` of a file answers, `mapped` being those its `as_view` names;
/// empty when the source does not say, which for Django means any.
pub(crate) fn view_methods(path: &Path, name: &str, mapped: Option<Vec<String>>, sources: &mut Sources) -> Vec<String> {
    let Some(file) = sources.file(path) else { return Vec::new() };
    if file.class(name).is_some() {
        let Some(c) = sources.class(&file, name) else { return Vec::new() };
        let (family, outside) = sources.family(&c);
        let own = |m: &str| family.iter().any(|f| f.class().defs.iter().any(|d| d.name == m.to_ascii_lowercase()));
        let allowed = allowed_methods(&family);
        let answers = |m: &str| match &mapped {
            Some(l) => l.iter().any(|x| x == m),
            None => own(m) || outside.iter().any(|b| methods_of(b).contains(&m)),
        };
        return ORDER.iter().filter(|m| answers(m) && allowed.as_ref().is_none_or(|a| a.iter().any(|x| x == *m))).map(|m| m.to_string()).collect();
    }
    // `@api_view(["GET", "POST"])`, `@require_http_methods(["GET"])`, `@require_POST`.
    let Some(tree) = ts::parse(&file.src) else { return Vec::new() };
    let s = file.src.as_str();
    let mut out = Vec::new();
    let root = tree.root_node();
    let mut c = root.walk();
    for n in root.named_children(&mut c).filter(|n| n.kind() == "decorated_definition") {
        if n.child_by_field_name("definition").and_then(|d| d.child_by_field_name("name")).is_none_or(|n| ts::text(n, s) != name) {
            continue;
        }
        let mut cc = n.walk();
        for e in n.named_children(&mut cc).filter(|d| d.kind() == "decorator").filter_map(|d| d.named_child(0)) {
            match ts::text(e, s).rsplit('.').next().unwrap_or("") {
                "require_GET" | "require_safe" => out = vec!["GET".to_string()],
                "require_POST" => out = vec!["POST".into()],
                _ if matches!(ts::call_name(e, s), Some("api_view" | "require_http_methods")) => {
                    let list = ts::args(e).0.first().map(|l| ts::string_list(*l, s)).unwrap_or_default();
                    // `@api_view()` alone is GET.
                    out = if list.is_empty() { vec!["GET".into()] } else { list.iter().map(|m| m.to_ascii_uppercase()).collect() };
                }
                _ => {}
            }
        }
    }
    out
}
