use super::*;
use std::path::PathBuf;

fn project(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let root = std::env::temp_dir().join(format!("litebrisk-web-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    for (rel, text) in files {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }
    root
}

fn rel(root: &Path, l: &Loc) -> String {
    format!("{}:{}", l.path.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/"), l.line + 1)
}

const DJANGO: &[(&str, &str)] = &[
    ("src/manage.py", "import os\nos.environ.setdefault('DJANGO_SETTINGS_MODULE', 'mysite.settings')\n"),
    ("src/mysite/__init__.py", ""),
    ("src/mysite/settings.py", "ROOT_URLCONF = \"mysite.urls\"\nTEMPLATES = [{\"DIRS\": [BASE_DIR / \"templates\"]}]\n"),
    (
        "src/mysite/urls.py",
        "from django.contrib import admin\nfrom django.urls import include, path\n\nurlpatterns = [\n    path(\"polls/\", include(\"polls.urls\")),\n    path(\"admin/\", admin.site.urls),\n]\n",
    ),
    ("src/polls/__init__.py", ""),
    (
        "src/polls/urls.py",
        "from django.urls import path, re_path\n\nfrom . import views\n\napp_name = \"polls\"\nurlpatterns = [\n    path(\"\", views.IndexView.as_view(), name=\"index\"),\n    path(\"<int:pk>/\", views.detail, name=\"detail\"),\n    re_path(r\"^archive/(?P<year>[0-9]{4})/$\", views.archive, name=\"archive\"),\n]\n",
    ),
    (
        "src/polls/views.py",
        "from django.shortcuts import render\nfrom django.views import generic\n\n\nclass IndexView(generic.ListView):\n    template_name = \"polls/index.html\"\n\n\ndef detail(request, pk):\n    return render(request, \"polls/detail.html\", {\"pk\": pk})\n\n\ndef archive(request, year):\n    return redirect(\"polls:index\")\n",
    ),
    ("src/polls/templates/polls/index.html", "{% extends \"base.html\" %}\n{% block content %}<a href=\"{% url 'polls:detail' q.id %}\">x</a>{% endblock %}\n"),
    ("src/polls/templates/polls/detail.html", "{% extends 'base.html' %}\n{% load static %}<link href=\"{% static 'polls/style.css' %}\">\n"),
    ("src/templates/base.html", "<html>{% block content %}{% endblock %}</html>\n"),
    ("src/polls/static/polls/style.css", "a {}\n"),
];

#[test]
fn django_routes_follow_include_and_namespace() {
    let root = project("django", DJANGO);
    let idx = Index::scan(&root);
    let routes: Vec<String> = idx.routes.iter().map(|r| format!("{} {} {}", r.path, r.name.clone().unwrap_or_default(), r.handler)).collect();
    assert_eq!(
        routes,
        [
            "/admin/  admin.site.urls",
            "/polls/ polls:index views.IndexView.as_view()",
            "/polls/<int:pk>/ polls:detail views.detail",
            "/polls/archive/(?P<year>[0-9]{4})/ polls:archive views.archive",
        ]
    );
    let detail = &idx.routes[2];
    assert_eq!(rel(&root, &detail.at), "src/polls/urls.py:8");
    assert_eq!(rel(&root, detail.handler_at.as_ref().unwrap()), "src/polls/views.py:9");
    assert_eq!(rel(&root, idx.routes[1].handler_at.as_ref().unwrap()), "src/polls/views.py:5");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn scan_of_a_file_list_is_the_same() {
    let mut files = DJANGO.to_vec();
    // A file that is not UTF-8 is skipped, as before.
    files.push(("api/app.py", "from fastapi import FastAPI\napp = FastAPI()\n\n@app.get(\"/items\")\ndef items(): ...\n"));
    let root = project("filelist", &files);
    std::fs::write(root.join("api/latin1.py"), b"# caf\xe9\nfrom flask import Flask\napp = Flask(__name__)\n@app.route('/x')\ndef x(): ...\n").unwrap();
    let a = Index::scan(&root);
    let b = Index::scan_files(&project::FileList::scan(&root));
    let show = |i: &Index| i.routes.iter().map(|r| format!("{:?} {} {}", r.framework, r.path, r.handler)).collect::<Vec<_>>();
    assert_eq!(show(&a), show(&b));
    assert!(show(&a).iter().any(|r| r.contains("/items")), "{:?}", show(&a));
    assert!(!show(&a).iter().any(|r| r.contains("/x")));
    assert_eq!(a.template_files, b.template_files);
    assert_eq!(a.py_files, b.py_files);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn django_include_under_two_prefixes_and_cycles() {
    let files: &[(&str, &str)] = &[
        ("mysite/settings.py", "ROOT_URLCONF = \"mysite.urls\"\n"),
        ("mysite/__init__.py", ""),
        ("mysite/urls.py", "from django.urls import include, path\n\nurlpatterns = [\n    path(\"api/\", include(\"api.urls\")),\n    path(\"v2/api/\", include(\"api.urls\")),\n]\n"),
        ("api/__init__.py", ""),
        // Includes itself: the walk stops instead of recursing.
        ("api/urls.py", "from django.urls import include, path\n\nfrom . import views\n\nurlpatterns = [\n    path(\"items/\", views.items),\n    path(\"again/\", include(\"api.urls\")),\n]\n"),
        ("api/views.py", "def items(request):\n    pass\n"),
    ];
    let root = project("django-twice", files);
    let idx = Index::scan(&root);
    let paths: Vec<&str> = idx.routes.iter().map(|r| r.path.as_str()).collect();
    assert_eq!(paths, ["/api/items/", "/v2/api/items/"]);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn django_references_resolve() {
    let root = project("django-refs", DJANGO);
    let idx = Index::scan(&root);
    let views = root.join("src/polls/views.py");
    let to = |r: Ref| idx.resolve(&views, &r).iter().map(|l| rel(&root, l)).collect::<Vec<_>>();
    assert_eq!(to(Ref::Template("polls/detail.html".into())), ["src/polls/templates/polls/detail.html:1"]);
    assert_eq!(to(Ref::Template("base.html".into())), ["src/templates/base.html:1"]);
    assert_eq!(to(Ref::Url("polls:detail".into())), ["src/polls/urls.py:8"]);
    // Without the namespace, as inside the app.
    assert_eq!(to(Ref::Url("detail".into())), ["src/polls/urls.py:8"]);
    assert_eq!(to(Ref::Module("polls.urls".into())), ["src/polls/urls.py:1"]);
    assert_eq!(to(Ref::Static("polls/style.css".into())), ["src/polls/static/polls/style.css:1"]);
    // Template → views and templates that use it.
    let base = idx.template_usages(&root.join("src/templates/base.html"));
    assert_eq!(base.iter().map(|l| rel(&root, l)).collect::<Vec<_>>(), ["src/polls/templates/polls/detail.html:1", "src/polls/templates/polls/index.html:1"]);
    let detail = idx.template_usages(&root.join("src/polls/templates/polls/detail.html"));
    assert_eq!(detail.iter().map(|l| rel(&root, l)).collect::<Vec<_>>(), ["src/polls/views.py:10"]);
    let _ = std::fs::remove_dir_all(&root);
}

const FASTAPI: &[(&str, &str)] = &[
        (
            "app/main.py",
            "from fastapi import FastAPI\nfrom fastapi.templating import Jinja2Templates\n\nfrom .routers import items, users\n\napp = FastAPI()\napp.include_router(items.router, prefix=\"/api\")\napp.include_router(users.router)\ntemplates = Jinja2Templates(directory=\"pages\")\n\n\n@app.get(\"/\")\nasync def root():\n    return {}\n",
        ),
        ("app/__init__.py", ""),
        ("app/routers/__init__.py", ""),
        (
            "app/routers/items.py",
            "from fastapi import APIRouter\n\nrouter = APIRouter(prefix=\"/items\", tags=[\"items\"])\n\n\n@router.get(\"/{item_id}\", name=\"item\")\nasync def read_item(item_id: int):\n    ...\n\n\n@router.api_route(\"/\", methods=[\"get\", \"post\"])\ndef items():\n    ...\n",
        ),
        ("app/routers/users.py", "from fastapi import APIRouter\n\nrouter = APIRouter()\n\n@router.websocket(\"/ws\")\nasync def ws(socket):\n    ...\n"),
        ("pages/index.html", "<p>{{ url_for('item', item_id=1) }}</p>\n"),
];

#[test]
fn fastapi_routes_with_router_prefixes() {
    let root = project("fastapi", FASTAPI);
    let idx = Index::scan(&root);
    let routes: Vec<String> = idx.routes.iter().map(|r| format!("{} {} {}", r.methods.join(","), r.path, r.name.clone().unwrap_or_default())).collect();
    assert_eq!(routes, ["GET / root", "GET,POST /api/items/ items", "GET /api/items/{item_id} item", "WS /ws ws"]);
    assert_eq!(rel(&root, idx.routes[2].handler_at.as_ref().unwrap()), "app/routers/items.py:7");
    assert_eq!(idx.template_dirs, [root.join("pages")]);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn flask_blueprints() {
    let root = project(
        "flask",
        &[
            ("app.py", "from flask import Flask\nfrom auth import bp\n\napp = Flask(__name__)\napp.register_blueprint(bp)\n\n\n@app.route(\"/\")\ndef index():\n    return render_template(\"index.html\")\n"),
            ("auth.py", "from flask import Blueprint\n\nbp = Blueprint(\"auth\", __name__, url_prefix=\"/auth\")\n\n\n@bp.route(\"/login\", methods=[\"GET\", \"POST\"])\ndef login():\n    ...\n"),
            ("templates/index.html", "<a href=\"{{ url_for('auth.login') }}\">"),
        ],
    );
    let idx = Index::scan(&root);
    let routes: Vec<String> = idx.routes.iter().map(|r| format!("{} {} {}", r.methods.join(","), r.path, r.name.clone().unwrap_or_default())).collect();
    assert_eq!(routes, ["GET / index", "GET,POST /auth/login auth.login"]);
    let app = root.join("app.py");
    assert_eq!(idx.resolve(&app, &Ref::Url("auth.login".into())).len(), 1);
    assert_eq!(idx.resolve(&app, &Ref::Url("login".into())).len(), 1);
    let _ = std::fs::remove_dir_all(&root);
}

fn at(src: &str, marker: &str) -> usize {
    src.find(marker).unwrap() + 1
}

#[test]
fn python_references_at_the_caret() {
    let src = "def detail(request):\n    x = reverse(\"polls:detail\", args=[1])\n    y = render(request, \"polls/detail.html\")\n    z = redirect(\"polls:index\")\n    w = redirect(\"/login/\")\n    u = include(\"polls.urls\")\n    s = url_for(\"static\", filename=\"css/a.css\")\n    plain = \"hello\"\n";
    assert_eq!(python_ref(src, at(src, "\"polls:detail")), Some(Ref::Url("polls:detail".into())));
    assert_eq!(python_ref(src, at(src, "\"polls/detail.html")), Some(Ref::Template("polls/detail.html".into())));
    assert_eq!(python_ref(src, at(src, "\"polls:index")), Some(Ref::Url("polls:index".into())));
    assert_eq!(python_ref(src, at(src, "\"/login/")), None);
    assert_eq!(python_ref(src, at(src, "\"polls.urls")), Some(Ref::Module("polls.urls".into())));
    assert_eq!(python_ref(src, at(src, "\"css/a.css")), Some(Ref::Static("css/a.css".into())));
    assert_eq!(python_ref(src, at(src, "\"hello")), None);
    assert_eq!(python_ref(src, at(src, "request):")), None);
    assert_eq!(templates_in_scope(src, at(src, "plain")), ["polls/detail.html"]);
}

#[test]
fn template_references_at_the_caret() {
    let src = "{% extends \"base.html\" %}\n{% include 'parts/nav.html' with x=1 %}\n<a href=\"{% url 'polls:detail' q.id %}\">{{ q }}</a>\n{% static 'css/a.css' %}\n{{ url_for('index') }} {{ url_for('static', filename='b.css') }}\n<p>'not/a.html'</p>\n";
    assert_eq!(template_ref(src, at(src, "\"base")), Some(Ref::Template("base.html".into())));
    assert_eq!(template_ref(src, at(src, "'parts")), Some(Ref::Template("parts/nav.html".into())));
    assert_eq!(template_ref(src, at(src, "'polls:detail")), Some(Ref::Url("polls:detail".into())));
    assert_eq!(template_ref(src, at(src, "'css/a")), Some(Ref::Static("css/a.css".into())));
    assert_eq!(template_ref(src, at(src, "'index")), Some(Ref::Url("index".into())));
    assert_eq!(template_ref(src, at(src, "'b.css")), Some(Ref::Static("b.css".into())));
    assert_eq!(template_ref(src, at(src, "'not/a")), None);
    assert_eq!(template_ref(src, at(src, "q }}")), None);
}

#[test]
fn concrete_paths_reach_their_routes() {
    assert!(route_matches("/items/{item_id}", "/items/42"));
    assert!(route_matches("/items/{item_id}", "/items/42/"));
    assert!(!route_matches("/items/{item_id}", "/items"));
    assert!(!route_matches("/items/{item_id}", "/items/42/x"));
    assert!(route_matches("/files/{p:path}", "/files/a/b/c.txt"));
    assert!(route_matches("/files/{p:path}/raw", "/files/a/b/raw"));
    assert!(!route_matches("/files/{p:path}", "/files"));
    assert!(route_matches("/polls/<int:pk>/", "/polls/7/"));
    assert!(!route_matches("/polls/<int:pk>/", "/polls/seven/"));
    assert!(route_matches("/polls/<int:pk>/", "/polls/{{id}}/"));
    assert!(route_matches("/", "/"));
    assert!(route_matches("/users/{id}/items", "/users/{}/items"));
    assert!(route_matches("/report-{year}.csv", "/report-2026.csv"));
}

#[test]
fn urls_lose_origin_query_and_variables() {
    assert_eq!(url_path("http://localhost:8000/items/1?q=2").as_deref(), Some("/items/1"));
    assert_eq!(url_path("{{host}}/items#top").as_deref(), Some("/items"));
    assert_eq!(url_path("/a").as_deref(), Some("/a"));
    assert_eq!(url_path("http://localhost:8000"), None);
    assert_eq!(url_path("items"), None);
}

#[test]
fn requests_in_http_files_and_test_clients() {
    let http = "### Item\nGET http://localhost:8000/api/items/1 HTTP/1.1\nAccept: */*\n\n###\n{{host}}/ws\n";
    let at = http.find("api").unwrap();
    assert_eq!(http_file_request(http, at), Some(Request { method: Some("GET".into()), path: "/api/items/1".into() }));
    assert_eq!(http_file_request(http, http.find("{{host}}").unwrap()), Some(Request { method: Some("GET".into()), path: "/ws".into() }));
    assert_eq!(http_file_request(http, http.find("Accept").unwrap()), None);

    let py = "def test_x(client):\n    r = client.post(\"/api/items/\", json={})\n    client.request(\"PUT\", \"/api/items/3\")\n    requests.get(f\"{BASE}/api/items/{n}\")\n    print(\"/api/items\")\n";
    let req = |needle: &str| python_request(py, py.find(needle).unwrap() + 2);
    assert_eq!(req("/api/items/\""), Some(Request { method: Some("POST".into()), path: "/api/items/".into() }));
    assert_eq!(req("/api/items/3"), Some(Request { method: Some("PUT".into()), path: "/api/items/3".into() }));
    assert_eq!(req("/api/items/{n}"), Some(Request { method: Some("GET".into()), path: "/api/items/{}".into() }));
    assert_eq!(req("/api/items\")"), None);
}

#[test]
fn requests_find_fastapi_handlers() {
    let root = project("requests", FASTAPI);
    let idx = Index::scan(&root);
    let to = |m: &str, p: &str| idx.request_targets(&Request { method: Some(m.into()), path: p.into() }).iter().map(|l| rel(&root, l)).collect::<Vec<_>>();
    assert_eq!(to("GET", "/api/items/5"), vec!["app/routers/items.py:7"]);
    assert_eq!(to("POST", "/api/items/"), vec!["app/routers/items.py:12"]);
    assert_eq!(to("DELETE", "/api/items/5"), Vec::<String>::new());
    assert_eq!(to("WS", "/ws"), vec!["app/routers/users.py:6"]);
    let found: Vec<String> = search(&idx.routes, "/api/items/5").iter().map(|r| r.path.clone()).collect();
    assert_eq!(found, vec!["/api/items/{item_id}"]);
    let found: Vec<String> = search(&idx.routes, "items post").iter().map(|r| r.path.clone()).collect();
    assert_eq!(found, vec!["/api/items/"]);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn requests_to_a_route() {
    let mut files = FASTAPI.to_vec();
    files.push((
        "requests.http",
        "### Item\nGET http://localhost:8000/api/items/1\n\n### Create\nPOST {{host}}/api/items/\nContent-Type: application/json\n\n{}\n",
    ));
    files.push((
        "tests/test_items.py",
        "def test_item(client):\n    assert client.get(\"/api/items/7\").status_code == 200\n    client.post('/api/items/', json={})\n",
    ));
    let root = project("requests-to", &files);
    let idx = Index::scan(&root);
    let item = idx.routes.iter().find(|r| r.path == "/api/items/{item_id}").unwrap();
    let got: Vec<String> = idx.requests_to(item).iter().map(|l| rel(&root, l)).collect();
    assert_eq!(got, ["requests.http:2", "tests/test_items.py:2"]);
    let list = idx.routes.iter().find(|r| r.path == "/api/items/").unwrap();
    let got: Vec<String> = idx.requests_to(list).iter().map(|l| rel(&root, l)).collect();
    assert_eq!(got, ["requests.http:5", "tests/test_items.py:3"]);
    let _ = std::fs::remove_dir_all(&root);
}

/// Labels completed at `¦` in `text` as the file `rel`.
fn complete(idx: &Index, root: &Path, rel: &str, text: &str) -> Vec<String> {
    let at = text.find('¦').unwrap();
    let src = text.replace('¦', "");
    let spot = if rel.ends_with(".py") { python_spot(&src, at) } else { template_spot(&src, at) };
    let Some((want, _)) = spot else { return Vec::new() };
    idx.complete(&root.join(rel), &src, at, want).into_iter().map(|i| i.label).collect()
}

#[test]
fn completion_in_a_django_project() {
    let mut files = DJANGO.to_vec();
    files.push(("src/polls/templatetags/__init__.py", ""));
    files.push(("src/polls/templatetags/poll_extras.py", "@register.filter\ndef votes(v): ...\n"));
    let root = project("complete", &files);
    let idx = Index::scan(&root);
    let detail = "src/polls/templates/polls/detail.html";
    let c = |text: &str| complete(&idx, &root, detail, text);
    assert_eq!(c("{% extends '¦' %}"), ["base.html", "polls/index.html"]);
    assert_eq!(c("{% url '¦' %}"), ["polls:archive", "polls:detail", "polls:index"]);
    assert_eq!(c("{% static '¦' %}"), ["polls/style.css"]);
    assert_eq!(c("{% extends 'base.html' %}{% block ¦ %}"), ["content"]);
    assert!(c("{% extends 'base.html' %}{% block content %}{% endblock %}{% block ¦ %}").is_empty());
    let vars = c("{% for a in b %}{{ ¦ }}");
    assert_eq!(&vars[..3], ["a", "forloop", "pk"]);
    assert!(vars.contains(&"request".to_string()));
    let tags = c("{% if x %}{% ¦");
    assert_eq!(&tags[..3], ["elif", "else", "endif"]);
    assert!(tags.contains(&"csrf_token".to_string()) && !tags.contains(&"static".to_string()));
    assert!(c("{% load static %}{% ¦").contains(&"static".to_string()));
    assert_eq!(c("{{ x|¦ }}")[0], "votes");
    assert_eq!(c("{% load ¦ %}")[..2], ["poll_extras", "static"]);
    assert_eq!(complete(&idx, &root, "src/polls/views.py", "render(request, '¦')"), ["base.html", "polls/detail.html", "polls/index.html"]);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn completion_in_a_flask_project() {
    let root = project(
        "complete-flask",
        &[
            ("app.py", "from flask import Flask, render_template\napp = Flask(__name__)\n\n@app.route('/')\ndef index():\n    return render_template('index.html', items=[1])\n"),
            ("templates/index.html", ""),
        ],
    );
    let idx = Index::scan(&root);
    let c = |text: &str| complete(&idx, &root, "templates/index.html", text);
    assert_eq!(c("{{ url_for('¦') }}"), ["index"]);
    assert_eq!(c("{% for i in x %}{{ ¦ }}")[..3], ["i", "loop", "items"]);
    assert!(c("{{ x|¦ }}").contains(&"tojson".to_string()));
    assert!(!c("{% ¦").contains(&"csrf_token".to_string()));
    let _ = std::fs::remove_dir_all(&root);
}
