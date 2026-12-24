//! A Django model: with Django REST Framework a serializer, a view set and its registration;
//! without it a form and two views that speak JSON. The migration is written by Django.

use super::{edit, is_secret, open_to_all, python, Entity, Part, Plan, Project};
use crate::classes::PyFile;
use crate::models::{call, Field, Type};
use i18n::{tr, trf};
use std::path::{Path, PathBuf};

/// The app a model is in: the folder with `models.py` or with the package `models`.
fn app_folder(model: &Path) -> Option<PathBuf> {
    let dir = model.parent()?;
    Some(if dir.file_name().is_some_and(|n| n == "models") { dir.parent()?.into() } else { dir.into() })
}

/// The file for the views, the serializers: `views.py`, or a file of the package `views`.
fn place(app: &Path, name: &str, one: &str) -> PathBuf {
    if app.join(name).is_dir() { app.join(name).join(format!("{one}.py")) } else { app.join(format!("{name}.py")) }
}

fn class_there(p: &Project, app: &Path, name: &str) -> bool {
    p.files.iter().any(|f| f.path.starts_with(app) && f.classes.iter().any(|c| c.name == name))
}

fn is_file(e: &Entity, f: &Field) -> bool {
    e.value(&f.name).and_then(call).is_some_and(|(n, _)| matches!(n.as_str(), "FileField" | "ImageField"))
}

fn is_many(f: &Field) -> bool {
    f.foreign.is_some() && matches!(f.ty, Type::List(_))
}

/// The file with the project's own `urlpatterns`.
fn root_urls(p: &Project) -> Option<std::rc::Rc<PyFile>> {
    let conf = p.files.iter().find_map(|f| f.src.lines().find_map(|l| crate::ts::literal_string(l.strip_prefix("ROOT_URLCONF")?.trim_start().strip_prefix('=')?.trim())));
    let path = conf.and_then(|m| crate::scan::resolve_module(p.idx, &p.idx.root.join("x.py"), &m));
    p.files.iter().find(|f| Some(&f.path) == path.as_ref()).or_else(|| p.files.iter().find(|f| f.src.contains("admin.site.urls"))).cloned()
}

/// `items = [...]` with one more line before its end.
fn add_to_list(src: &str, list: &str, line: &str) -> Option<String> {
    let tree = crate::ts::parse(src)?;
    let root = tree.root_node();
    let mut c = root.walk();
    let at = root.named_children(&mut c).find_map(|st| {
        let a = st.named_child(0).filter(|a| a.kind() == "assignment")?;
        let right = a.child_by_field_name("right")?;
        (crate::ts::text(a.child_by_field_name("left")?, src) == list && right.kind() == "list").then(|| (right.start_byte(), right.end_byte()))
    })?;
    let inner = src[at.0 + 1..at.1 - 1].trim_end();
    let comma = if inner.trim().is_empty() || inner.ends_with(',') { "" } else { "," };
    Some(format!("{}{inner}{comma}\n    {line},\n]{}", &src[..=at.0], &src[at.1..]))
}

fn app_urls(p: &Project, app: &Path, plan: &mut Plan) -> Option<PathBuf> {
    let at = app.join("urls.py");
    let base = p.base();
    let module = p.module(&base, &at);
    let known = p.files.iter().any(|f| f.src.contains(&format!("{module}\"")) || f.src.contains(&format!("{module}'")));
    if at.exists() || known {
        return Some(at);
    }
    // A new one is of no use until the project's own includes it.
    let Some(root) = root_urls(p) else {
        plan.notes.push(trf("The project's own urls.py was not found: include {module} there yourself", &[("module", &module)]));
        return Some(at);
    };
    let name = app.file_name().unwrap_or_default().to_string_lossy().replace('_', "-");
    let line = format!("path(\"{name}/\", include(\"{module}\"))");
    if add_to_list(&root.src, "urlpatterns", &line).is_none() {
        plan.notes.push(trf("The project's own urls.py was not found: include {module} there yourself", &[("module", &module)]));
        return Some(at);
    }
    p.change(plan, Part::Application, &root.path, |s| {
        let s = add_to_list(s, "urlpatterns", &line).unwrap_or_else(|| s.into());
        edit::import(&edit::import(&s, "django.urls", "path"), "django.urls", "include")
    });
    Some(at)
}

/// The name a view has in `reverse()`.
fn reversed(p: &Project, urls: &Path, name: &str) -> String {
    let own = p.text(urls).and_then(|s| s.lines().find_map(|l| crate::ts::literal_string(l.strip_prefix("app_name")?.trim_start().strip_prefix('=')?.trim())));
    own.map_or_else(|| name.to_string(), |a| format!("{a}:{name}"))
}

/// Whether a test can make one: a required link to another object needs that object first.
fn can_be_made(e: &Entity) -> bool {
    !e.given().any(|f| (f.foreign.is_some() && !f.optional && !f.has_default) || (is_file(e, f) && !f.has_default && !f.optional))
}

fn test_file(p: &Project, app: &Path, e: &Entity) -> PathBuf {
    let dir = app.join("tests");
    let in_project = p.idx.root.join("tests");
    if dir.is_dir() {
        dir.join(format!("test_{}.py", e.many))
    } else if in_project.is_dir() && !app.join("tests.py").exists() {
        in_project.join(format!("test_{}.py", e.many))
    } else {
        app.join("tests.py")
    }
}

pub fn plan(p: &mut Project, e: &Entity) -> Result<Plan, String> {
    let app = app_folder(&e.file.path).ok_or_else(|| tr("The app of the model was not found").to_string())?;
    let label = app.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let mut plan = Plan { django_app: Some(label), ..Plan::default() };
    let rest = p.files.iter().any(|f| f.src.contains("rest_framework"));
    let (view, second) = if rest { (format!("{}ViewSet", e.name()), format!("{}Serializer", e.name())) } else { (format!("{}_list", e.one), format!("{}Form", e.name())) };
    let has_view = class_there(p, &app, &view) || p.files.iter().any(|f| f.path.starts_with(&app) && f.src.lines().any(|l| l.starts_with(&format!("def {view}("))));
    if has_view {
        return Err(trf("{name} is there already", &[("name", &view)]));
    }
    let files: Vec<String> = e.model.fields.iter().filter(|f| is_file(e, f)).map(|f| f.name.clone()).collect();
    if !rest && !files.is_empty() {
        plan.notes.push(trf("Files are not taken as JSON, so these fields are left out: {names}", &[("names", &files.join(", "))]));
    }
    if rest {
        rest_framework(p, e, &app, &second, &view, &mut plan);
    } else {
        json_views(p, e, &app, &second, &mut plan);
    }
    plan.notes.push(open_to_all());
    Ok(plan)
}

fn model_import(p: &Project, app: &Path, from: &Path) -> String {
    let base = p.base();
    let models = if app.join("models.py").exists() { app.join("models.py") } else { app.join("models").join("__init__.py") };
    p.import_path(&base, from, &models)
}

/// The names in a Python list.
fn list<'a>(names: impl Iterator<Item = &'a str>) -> String {
    format!("[{}]", names.map(|n| format!("\"{n}\"")).collect::<Vec<_>>().join(", "))
}

fn rest_framework(p: &mut Project, e: &Entity, app: &Path, serializer: &str, view: &str, plan: &mut Plan) {
    let base = p.base();
    let (name, one, many) = (e.name(), &e.one, &e.many);
    let serializers = place(app, "serializers", one);
    if !class_there(p, app, serializer) {
        let shown = e.model.fields.iter().map(|f| f.name.as_str());
        let mut body = format!("class {serializer}(serializers.ModelSerializer):\n    class Meta:\n        model = {name}\n        fields = {}\n", list(shown));
        let made: Vec<&str> = e.model.fields.iter().filter(|f| f.made && !f.primary).map(|f| f.name.as_str()).collect();
        if !made.is_empty() {
            body.push_str(&format!("        read_only_fields = {}\n", list(made.into_iter())));
        }
        let secret: Vec<&str> = e.model.fields.iter().filter(|f| is_secret(&f.name)).map(|f| f.name.as_str()).collect();
        if !secret.is_empty() {
            let rows: String = secret.iter().map(|n| format!("            \"{n}\": {{\"write_only\": True}},\n")).collect();
            body.push_str(&format!("        extra_kwargs = {{\n{rows}        }}\n"));
        }
        let models = model_import(p, app, &serializers);
        p.change(plan, Part::Schemas, &serializers, |s| edit::import(&edit::import(&edit::append(s, &body), "rest_framework", "serializers"), &models, name));
    }
    let views = place(app, "views", one);
    let (models, from) = (model_import(p, app, &views), p.import_path(&base, &views, &serializers));
    let body = format!("class {view}(viewsets.ModelViewSet):\n    queryset = {name}.objects.order_by(\"pk\")\n    serializer_class = {serializer}\n");
    p.change(plan, Part::Routes, &views, |s| {
        let s = edit::import(&edit::append(s, &body), "rest_framework", "viewsets");
        edit::import(&edit::import(&s, &models, name), &from, serializer)
    });
    let route = many.replace('_', "-");
    // Where the project registers its view sets: in the app, else in one place for all.
    let registers = |f: &PyFile| f.src.contains("DefaultRouter(") || f.src.contains("SimpleRouter(");
    let own = p.files.iter().find(|f| f.path == app.join("urls.py") && registers(f)).cloned();
    let shared = own.or_else(|| p.files.iter().find(|f| registers(f) && !f.path.starts_with(app) && !app.join("urls.py").exists() && !edit::calls(&f.src, "register").is_empty()).cloned());
    // A basename of its own is not needed: the query set names the model.
    let urls = match &shared {
        Some(f) => f.path.clone(),
        None => app_urls(p, app, plan).unwrap_or_else(|| app.join("urls.py")),
    };
    let router = shared.as_ref().and_then(|f| edit::made_by(&f.src, "DefaultRouter").or_else(|| edit::made_by(&f.src, "SimpleRouter")));
    let from = p.import_path(&base, &urls, &views);
    let line = |r: &str, sample: Option<&str>| {
        // `views.ItemViewSet` where the others are written so.
        let whole = sample.is_some_and(|t| t.contains("views."));
        (format!("{r}.register(\"{route}\", {}{view})", if whole { "views." } else { "" }), whole)
    };
    p.change(plan, Part::Application, &urls, |s| {
        let add = |s: &str, whole: bool| if whole { s.to_string() } else { edit::import(s, &from, view) };
        match &router {
            Some((r, made)) => {
                let calls = edit::calls(s, "register");
                let (text, whole) = line(r, calls.last().map(|(_, t)| t.as_str()));
                add(&edit::after_statement(s, calls.last().map_or(*made, |(at, _)| *at), &text), whole)
            }
            None => {
                let (text, _) = line("router", None);
                let made = format!("router = DefaultRouter()\n{text}\n");
                let s = if s.trim().is_empty() {
                    format!("{made}\nurlpatterns = router.urls\n")
                } else {
                    // The patterns that are there stay, and the router's follow.
                    format!("{}urlpatterns += router.urls\n", edit::append(s, &format!("{made}\n")))
                };
                add(&edit::import(&s, "rest_framework.routers", "DefaultRouter"), false)
            }
        }
    });
    let at = test_file(p, app, e);
    let (all, single) = (reversed(p, &urls, &format!("{}-list", name.to_lowercase())), reversed(p, &urls, &format!("{}-detail", name.to_lowercase())));
    write_tests(p, e, &at, "rest_framework.test", "APITestCase", &all, &single, "\"results\"", plan);
}

fn json_views(p: &mut Project, e: &Entity, app: &Path, form: &str, plan: &mut Plan) {
    let base = p.base();
    let (name, one, many) = (e.name(), &e.one, &e.many);
    let forms = place(app, "forms", one);
    if !class_there(p, app, form) {
        let taken = e.given().filter(|f| !is_file(e, f)).map(|f| f.name.as_str());
        let body = format!("class {form}(forms.ModelForm):\n    class Meta:\n        model = {name}\n        fields = {}\n", list(taken));
        let models = model_import(p, app, &forms);
        p.change(plan, Part::Schemas, &forms, |s| edit::import(&edit::import(&edit::append(s, &body), "django", "forms"), &models, name));
    }
    let views = place(app, "views", one);
    let (models, from) = (model_import(p, app, &views), p.import_path(&base, &views, &forms));
    let rows: String = e
        .model
        .fields
        .iter()
        .filter(|f| !is_secret(&f.name) && !is_file(e, f))
        .map(|f| match (is_many(f), f.foreign.is_some()) {
            (true, _) => format!("        \"{0}\": [x.pk for x in {one}.{0}.all()],\n", f.name),
            (false, true) => format!("        \"{0}\": {one}.{0}_id,\n", f.name),
            _ => format!("        \"{0}\": {one}.{0},\n", f.name),
        })
        .collect();
    let body = format!(
        "def {one}_data({one}):\n    return {{\n{rows}    }}\n\n\n\
def {one}_save(request, {one}, status):\n    try:\n        data = json.loads(request.body)\n    except ValueError:\n        data = None\n    if not isinstance(data, dict):\n        return JsonResponse({{\"errors\": \"A JSON object is needed\"}}, status=400)\n    form = {form}(data, instance={one})\n    if not form.is_valid():\n        return JsonResponse({{\"errors\": form.errors}}, status=400)\n    return JsonResponse({one}_data(form.save()), status=status)\n\n\n\
@require_http_methods([\"GET\", \"POST\"])\ndef {one}_list(request):\n    if request.method == \"POST\":\n        return {one}_save(request, {name}(), 201)\n    return JsonResponse({{\"{many}\": [{one}_data(x) for x in {name}.objects.order_by(\"pk\")]}})\n\n\n\
@require_http_methods([\"GET\", \"PUT\", \"DELETE\"])\ndef {one}_detail(request, pk):\n    {one} = get_object_or_404({name}, pk=pk)\n    if request.method == \"DELETE\":\n        {one}.delete()\n        return HttpResponse(status=204)\n    if request.method == \"PUT\":\n        return {one}_save(request, {one}, 200)\n    return JsonResponse({one}_data({one}))\n"
    );
    p.change(plan, Part::Routes, &views, |s| {
        let s = edit::append(s, &body);
        let needs = [("json", ""), ("django.http", "HttpResponse"), ("django.http", "JsonResponse"), ("django.shortcuts", "get_object_or_404"), ("django.views.decorators.http", "require_http_methods")];
        let s = needs.iter().fold(s, |s, (m, n)| edit::import(&s, m, n));
        edit::import(&edit::import(&s, &from, form), &models, name)
    });
    let Some(urls) = app_urls(p, app, plan) else { return };
    let from = p.import_path(&base, &urls, &views);
    let route = many.replace('_', "-");
    let key = match e.primary.ty {
        Type::Int => "int",
        Type::Uuid => "uuid",
        _ => "str",
    };
    let (list_line, detail_line) = (format!("path(\"{route}/\", {one}_list, name=\"{one}_list\")"), format!("path(\"{route}/<{key}:pk>/\", {one}_detail, name=\"{one}_detail\")"));
    p.change(plan, Part::Application, &urls, |s| {
        let s = add_to_list(s, "urlpatterns", &list_line).and_then(|s| add_to_list(&s, "urlpatterns", &detail_line)).unwrap_or_else(|| {
            let lines = format!("urlpatterns = [\n    {list_line},\n    {detail_line},\n]\n");
            if s.contains("urlpatterns") { edit::append(s, &lines.replacen("urlpatterns =", "urlpatterns +=", 1)) } else { edit::append(s, &lines) }
        });
        let s = edit::import(&s, "django.urls", "path");
        edit::import(&edit::import(&s, &from, &format!("{one}_list")), &from, &format!("{one}_detail"))
    });
    let at = test_file(p, app, e);
    let (all, single) = (reversed(p, &urls, &format!("{one}_list")), reversed(p, &urls, &format!("{one}_detail")));
    write_tests(p, e, &at, "django.test", "TestCase", &all, &single, &format!("\"{many}\""), plan);
}

#[allow(clippy::too_many_arguments)]
fn write_tests(p: &mut Project, e: &Entity, at: &Path, module: &str, case: &str, all: &str, single: &str, inside: &str, plan: &mut Plan) {
    let (name, one) = (e.name(), &e.one);
    let class = format!("{name}ApiTests");
    if p.files.iter().any(|f| f.path == at && f.classes.iter().any(|c| c.name == class)) {
        return;
    }
    let rest = case == "APITestCase";
    let base = p.base();
    let app = app_folder(&e.file.path).unwrap_or_default();
    let mut body = format!("class {class}({case}):\n");
    let has_model = !can_be_made(e);
    if has_model {
        plan.notes.push(trf("The test only reads: {name} needs other objects or files to be made", &[("name", name)]));
        body.push_str(&format!("    def test_empty_list(self):\n        answer = self.client.get(reverse(\"{all}\"))\n        self.assertEqual(answer.status_code, 200, answer.content)\n\n    def test_missing(self):\n        self.assertFalse({name}.objects.exists())\n        answer = self.client.get(reverse(\"{single}\", args=[{}]))\n        self.assertEqual(answer.status_code, 404)\n", missing_key(e)));
    } else {
        let mut data = e.example(&mut p.sources);
        if let Some(m) = data.as_object_mut() {
            // An empty value of a field that has to have one is no example.
            m.retain(|k, _| e.model.fields.iter().any(|f| f.name == *k && !(f.foreign.is_some() && (f.optional || f.has_default)) && !(is_file(e, f))));
        }
        let format_ = if rest { "format=\"json\"" } else { "content_type=\"application/json\"" };
        let change = if rest { "patch" } else { "put" };
        body.push_str(&format!("    data = {}\n\n    def create(self):\n        answer = self.client.post(reverse(\"{all}\"), self.data, {format_})\n        self.assertEqual(answer.status_code, 201, answer.content)\n        return answer.json()\n\n", python(&data, 4)));
        let pk = &e.primary.name;
        let probe = e.probe().map(|(f, _, b)| (f.name.clone(), python(&b, 0)));
        let same = probe.as_ref().map(|(n, _)| format!("        self.assertEqual({one}[\"{n}\"], self.data[\"{n}\"])\n")).unwrap_or_default();
        let page = if rest { format!("        found = answer.json()\n        self.assertIn({one}, found if isinstance(found, list) else found[{inside}])\n") } else { format!("        self.assertIn({one}, answer.json()[{inside}])\n") };
        body.push_str(&format!("    def test_create_and_read(self):\n        {one} = self.create()\n{same}        self.assertEqual(self.client.get(reverse(\"{single}\", args=[{one}[\"{pk}\"]])).json(), {one})\n        answer = self.client.get(reverse(\"{all}\"))\n{page}\n"));
        if let Some((n, v)) = probe {
            body.push_str(&format!("    def test_update(self):\n        {one} = self.create()\n        answer = self.client.{change}(reverse(\"{single}\", args=[{one}[\"{pk}\"]]), {{**self.data, \"{n}\": {v}}}, {format_})\n        self.assertEqual(answer.status_code, 200, answer.content)\n        self.assertEqual(answer.json()[\"{n}\"], {v})\n\n"));
        }
        body.push_str(&format!("    def test_delete(self):\n        {one} = self.create()\n        address = reverse(\"{single}\", args=[{one}[\"{pk}\"]])\n        self.assertEqual(self.client.delete(address).status_code, 204)\n        self.assertEqual(self.client.get(address).status_code, 404)\n"));
    }
    let models = if at.starts_with(&app) { model_import(p, &app, at) } else { p.module(&base, &app.join("models.py")) };
    p.change(plan, Part::Tests, at, |s| {
        // What `startapp` leaves in the file.
        let s = s.replace("# Create your tests here.", "");
        let s = edit::import(&edit::import(&edit::append(&s, &body), module, case), "django.urls", "reverse");
        if has_model { edit::import(&s, &models, name) } else { s }
    });
}

fn missing_key(e: &Entity) -> String {
    match e.primary.ty {
        Type::Int => "1".into(),
        Type::Uuid => "\"123e4567-e89b-42d3-a456-426614174000\"".into(),
        _ => "\"none\"".into(),
    }
}
