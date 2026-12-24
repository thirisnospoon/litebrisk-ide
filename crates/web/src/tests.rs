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

const DRF: &[(&str, &str)] = &[
    ("site/settings.py", "ROOT_URLCONF = \"site.urls\"\n"),
    ("site/urls.py", "from django.urls import include, path\nfrom shop.api import router\n\nurlpatterns = [\n    path(\"api/\", include((router.urls, \"shop\"), namespace=\"v1\")),\n    path(\"plain/\", include(\"shop.urls\")),\n]\n"),
    ("shop/__init__.py", ""),
    (
        "shop/api.py",
        "from rest_framework import routers\nfrom . import views\nfrom .views import NoteViewSet as Notes\n\nrouter = routers.DefaultRouter()\nrouter.register(r\"items\", views.ItemViewSet)\nrouter.register(\"notes\", Notes, basename=\"note\")\nrouter.register(\"ghosts\", views.Missing)\nadmin.site.register(Item)\n",
    ),
    (
        "shop/urls.py",
        "from rest_framework.routers import SimpleRouter\nfrom .views import ReadViewSet\nfrom . import views\n\nsimple = SimpleRouter(trailing_slash=False)\nsimple.register(\"read\", ReadViewSet, \"read\")\nurlpatterns = [\n    path(\"up/\", views.Up.as_view()),\n    path(\"hi/\", views.hi),\n    path(\"any/\", views.anything),\n] + simple.urls\n",
    ),
    (
        "shop/views.py",
        "from rest_framework import generics, mixins, viewsets\nfrom rest_framework.decorators import action, api_view\nfrom .base import Base\n\n\nclass ItemViewSet(Base):\n    queryset = Item.objects.all()\n    lookup_field = \"slug\"\n    http_method_names = [\"get\", \"post\"]\n\n    @action(detail=True, methods=[\"post\"], url_path=\"buy-now\")\n    def buy_it(self, request, slug=None): ...\n\n    @action(detail=False)\n    def top_ten(self, request): ...\n\n\nclass NoteViewSet(mixins.CreateModelMixin, viewsets.GenericViewSet):\n    def destroy(self, request, pk): ...\n\n\nclass ReadViewSet(viewsets.ReadOnlyModelViewSet):\n    pass\n\n\nclass Up(generics.RetrieveAPIView):\n    def delete(self, request): ...\n\n\n@api_view([\"GET\", \"POST\"])\ndef hi(request): ...\n\n\ndef anything(request): ...\n",
    ),
    ("shop/base.py", "from rest_framework.viewsets import ModelViewSet\n\n\nclass Base(ModelViewSet):\n    pass\n"),
];

#[test]
fn routers_of_rest_framework() {
    let root = project("drf", DRF);
    let idx = Index::scan(&root);
    let routes: Vec<String> = idx.routes.iter().map(|r| format!("{} {} {} {}", r.path, r.methods.join(","), r.name.clone().unwrap_or("-".into()), r.handler)).collect();
    assert_eq!(
        routes,
        [
            "/api/ GET v1:api-root DefaultRouter",
            "/api/ghosts/  - views.Missing",
            "/api/items/ GET,POST v1:item-list views.ItemViewSet",
            "/api/items/<slug>/ GET v1:item-detail views.ItemViewSet",
            "/api/items/<slug>/buy-now/ POST v1:item-buy-it views.ItemViewSet.buy_it",
            "/api/items/top_ten/ GET v1:item-top-ten views.ItemViewSet.top_ten",
            "/api/notes/ POST v1:note-list Notes",
            "/api/notes/<pk>/ DELETE v1:note-detail Notes",
            "/plain/any/  - views.anything",
            "/plain/hi/ GET,POST - views.hi",
            "/plain/read GET read-list ReadViewSet",
            "/plain/read/<pk> GET read-detail ReadViewSet",
            "/plain/up/ GET,DELETE - views.Up.as_view()",
        ]
    );
    let buy = &idx.routes[4];
    assert_eq!((rel(&root, &buy.at), rel(&root, buy.handler_at.as_ref().unwrap())), ("shop/api.py:6".into(), "shop/views.py:12".into()));
    assert_eq!(rel(&root, idx.routes[2].handler_at.as_ref().unwrap()), "shop/views.py:6");
    let _ = std::fs::remove_dir_all(&root);
}

/// The addresses of a project as `/a/ GET,POST ns:name`.
fn listed(idx: &Index) -> Vec<String> {
    idx.routes.iter().map(|r| format!("{} {} {}", r.path, r.methods.join(","), r.name.clone().unwrap_or("-".into()))).collect()
}

#[test]
fn lists_of_addresses_in_include() {
    let root = project(
        "urllists",
        &[
            ("site/settings.py", "ROOT_URLCONF = \"site.urls\"\n"),
            (
                "site/urls.py",
                "from django.urls import include, path\nfrom rest_framework.routers import SimpleRouter\nfrom blog import urls as blog_urls\nfrom blog.urls import feeds\n\nrouter = SimpleRouter()\nrouter.register(\"notes\", Notes, basename=\"note\")\n\napi = [\n    path(\"a/\", a, name=\"a\"),\n    path(\"deep/\", include([path(\"b/\", b)] + router.urls)),\n]\nlanguages = [path(\"lang/\", lang)]\nurlpatterns = [\n    path(\"v1/\", include(api)),\n    path(\"v2/\", include((api, \"two\"))),\n    path(\"blog/\", include(blog_urls)),\n    path(\"feeds/\", include(feeds)),\n    path(\"loop/\", include(loop)),\n    *router.urls,\n]\nloop = [path(\"x/\", include(loop)), path(\"y/\", y)]\nurlpatterns += wrapped(languages)\n",
            ),
            ("blog/__init__.py", ""),
            ("blog/urls.py", "app_name = \"blog\"\nfeeds = [path(\"rss/\", rss)]\nurlpatterns = [path(\"\", index, name=\"index\")]\n"),
        ],
    );
    assert_eq!(
        listed(&Index::scan(&root)),
        [
            "/blog/  blog:index",
            "/feeds/rss/  -",
            "/lang/  -",
            "/loop/y/  -",
            "/notes/  note-list",
            "/v1/a/  a",
            "/v1/deep/b/  -",
            "/v1/deep/notes/  note-list",
            "/v2/a/  two:a",
            "/v2/deep/b/  -",
            "/v2/deep/notes/  two:note-list",
        ]
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn methods_of_rest_framework() {
    let root = project(
        "drfmethods",
        &[
            (
                "shop/urls.py",
                "from rest_framework.routers import DefaultRouter, SimpleRouter\nfrom . import views\n\nother = SimpleRouter()\nother.register(\"pages\", views.Pages, basename=\"page\")\nrouter = DefaultRouter()\nrouter.registry.extend(other.registry)\nurlpatterns = [\n    path(\"map/\", views.Pages.as_view({\"get\": \"list\", \"delete\": \"clear\"})),\n    path(\"named/\", views.Pages.as_view(actions={\"post\": \"create\"})),\n    path(\"narrow/\", views.Narrow.as_view()),\n] + router.urls\n",
            ),
            (
                "shop/views.py",
                "from rest_framework import viewsets\nfrom rest_framework.decorators import action\nfrom rest_framework.views import APIView\n\n\nclass Pages(viewsets.ViewSet):\n    http_method_names = [\"get\", \"post\", \"delete\"]\n\n    def list(self, request): ...\n\n    @action([\"post\", \"patch\"], True, \"put-on\")\n    def cover(self, request, pk=None): ...\n\n    @cover.mapping.delete\n    def uncover(self, request, pk=None): ...\n\n    @action(detail=False, methods=[\"put\"])\n    def never(self, request): ...\n\n\nclass Page(APIView):\n    def get(self, request): ...\n\n    def post(self, request): ...\n\n\nclass Narrow(Page):\n    http_method_names = [\"get\"]\n",
            ),
        ],
    );
    assert_eq!(
        listed(&Index::scan(&root)),
        ["/ GET api-root", "/map/ GET,DELETE -", "/named/ POST -", "/narrow/ GET -", "/pages/ GET page-list", "/pages/<pk>/put-on/ POST,DELETE page-cover"]
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn serializers_of_rest_framework() {
    let root = project(
        "drfserializers",
        &[
            ("shop/urls.py", "from rest_framework.routers import SimpleRouter\nfrom .views import Items\nrouter = SimpleRouter()\nrouter.register(\"items\", Items, \"item\")\nurlpatterns = router.urls\n"),
            ("shop/views.py", "from rest_framework import viewsets\nfrom rest_framework.decorators import action\nfrom .serializers import Order, Short\n\n\nclass Items(viewsets.ModelViewSet):\n    serializer_class = Short\n\n    @action(detail=False, methods=[\"post\"], serializer_class=Order)\n    def order(self, request): ...\n"),
            (
                "shop/serializers.py",
                "from rest_framework import serializers\nfrom .models import Item, Size\n\n\nclass Full(serializers.ModelSerializer):\n    label = serializers.StringRelatedField()\n    class Meta:\n        model = Item\n        fields = \"__all__\"\n        extra_kwargs = {\"count\": {\"read_only\": True}, \"name\": {\"required\": False}}\n\n\nclass Short(Full):\n    class Meta(Full.Meta):\n        fields = None\n        exclude = [\"note\"]\n\n\nclass Order(serializers.Serializer):\n    pick = serializers.ChoiceField(choices=[(\"a\", \"First, one\"), (\"b\", \"Second\")])\n    size = serializers.ChoiceField(choices=Size.choices)\n    many = serializers.MultipleChoiceField(choices=[\"x\", \"y\"])\n    numbers = serializers.ListField(child=serializers.IntegerField())\n    words = serializers.DictField(child=serializers.CharField())\n    ip = serializers.IPAddressField()\n    amount = serializers.IntegerField(min_value=5)\n    secret = serializers.CharField(min_length=8)\n",
            ),
            ("shop/models.py", "from django.db import models\n\n\nclass Size(models.TextChoices):\n    S = \"s\", \"Small\"\n\n\nclass Item(models.Model):\n    name = models.CharField(max_length=80)\n    count = models.IntegerField()\n    note = models.TextField()\n    ip = models.GenericIPAddressField()\n"),
        ],
    );
    let idx = Index::scan(&root);
    let of = |path: &str| idx.example(idx.routes.iter().find(|r| r.path == path).unwrap(), "POST").json.unwrap().to_string();
    assert_eq!(of("/items/"), r#"{"name":"string","ip":"127.0.0.1"}"#);
    assert_eq!(of("/items/order/"), r#"{"pick":"a","size":"s","many":["x"],"numbers":[1],"words":{"key":"string"},"ip":"127.0.0.1","amount":5,"secret":"stringst"}"#);
    let _ = std::fs::remove_dir_all(&root);
}

const SHOP: &[(&str, &str)] = &[
    (
        "app/main.py",
        "from typing import Annotated\nfrom uuid import UUID\nfrom fastapi import Body, Depends, FastAPI, File, Form, Header, Query, Request, UploadFile\nfrom .schemas import Item, Kind\n\napp = FastAPI()\n\n\n@app.put(\"/items/{item_id}\")\nasync def change(\n    request: Request,\n    item_id: UUID,\n    item: Item,\n    q: str,\n    limit: int = 10,\n    kind: Annotated[Kind | None, Query()] = None,\n    size: int = Query(..., gt=0),\n    x_trace: str = Header(),\n    db=Depends(get_db),\n    user: Annotated[str, Depends(who)] = None,\n):\n    ...\n\n\n@app.post(\"/many\")\ndef many(items: list[Item], note: str = Body()): ...\n\n\n@app.post(\"/up\")\ndef up(file: UploadFile, name: Annotated[str, Form()], other: bytes = File(None)): ...\n",
    ),
    (
        "app/schemas.py",
        "import enum\nfrom datetime import date\nfrom decimal import Decimal\nfrom typing import ClassVar, Literal, Optional\nfrom pydantic import BaseModel, EmailStr, Field\nfrom .base import Named\n\n\nclass Kind(str, enum.Enum):\n    NEW = \"new\"\n    USED = \"used\"\n\n\nclass Owner(BaseModel):\n    email: EmailStr\n\n\nclass Item(Named):\n    model_config = {}\n    registry: ClassVar[dict] = {}\n    price: Decimal = Field(gt=0)\n    count: int = 1_000\n    kind: Kind = Kind.NEW\n    born: Optional[date] = None\n    owner: Owner\n    tags: list[str] = Field(default_factory=list)\n    parent: \"Item | None\" = None\n    size: Literal[\"s\", \"m\"]\n    code: str = Field(max_length=3)\n",
    ),
    ("app/base.py", "from pydantic import BaseModel\n\n\nclass Named(BaseModel):\n    name: str = Field(examples=[\"Чай\", \"Кава\"])\n"),
    (
        "app/tables.py",
        "from sqlalchemy import Boolean, Column, DateTime, ForeignKey, Integer, String, func\nfrom sqlalchemy.orm import Mapped, mapped_column, relationship\nfrom sqlmodel import Field, Relationship, SQLModel\n\n\nclass Old(Base):\n    __tablename__ = \"olds\"\n    id = Column(Integer, primary_key=True)\n    name = Column(String(50), nullable=False, unique=True)\n    owner_id = Column(ForeignKey(\"users.id\"))\n    on = Column(Boolean, default=True, nullable=False)\n    made_at = Column(DateTime, server_default=func.now())\n    owner = relationship(\"User\")\n\n\nclass New(Base):\n    __tablename__ = \"news\"\n    id: Mapped[int] = mapped_column(primary_key=True)\n    title: Mapped[str] = mapped_column(String(9))\n    note: Mapped[str | None]\n    items: Mapped[list[\"Old\"]] = relationship()\n\n\nclass Hero(SQLModel, table=True):\n    id: int | None = Field(default=None, primary_key=True)\n    name: str = Field(index=True)\n    team_id: int | None = Field(default=None, foreign_key=\"team.id\")\n    team: Team | None = Relationship()\n",
    ),
];

#[test]
fn examples_come_from_the_handler() {
    let root = project("example", SHOP);
    let idx = Index::scan(&root);
    let of = |path: &str, m: &str| idx.example(idx.routes.iter().find(|r| r.path == path).unwrap(), m);
    let e = of("/items/{item_id}", "PUT");
    assert_eq!(e.path, [("item_id".to_string(), "123e4567-e89b-42d3-a456-426614174000".to_string())]);
    assert_eq!(e.query, [("q".to_string(), "string".to_string()), ("size".into(), "1".into())]);
    assert_eq!(e.optional, ["limit", "kind"]);
    assert_eq!(e.headers, [("x-trace".to_string(), "string".to_string())]);
    assert_eq!(
        e.json.unwrap().to_string(),
        r#"{"name":"Чай","price":"1.50","count":1000,"kind":"new","born":"2026-01-31","owner":{"email":"user@example.com"},"tags":["string"],"parent":null,"size":"s","code":"str"}"#
    );
    let many = of("/many", "POST").json.unwrap();
    assert!(many["items"][0]["name"] == "Чай" && many["note"] == "string", "{many}");
    let up = of("/up", "POST");
    assert_eq!(up.form, [("file".to_string(), String::new(), true), ("name".into(), "string".into(), false), ("other".into(), String::new(), true)]);
    assert_eq!(up.json, None);

    let path = root.join("app/tables.py");
    let shown = |m: &Model| {
        let f = |f: &Field| format!("{}:{:?}{}{}{}{}", f.name, f.ty, if f.optional { "?" } else { "" }, if f.primary { "#" } else { "" }, if f.made { "!" } else { "" }, f.foreign.as_ref().map(|t| format!("->{t}")).unwrap_or_default());
        format!("{} {} {} {}", m.name, m.kind.name(), m.table.clone().unwrap_or_default(), m.fields.iter().map(f).collect::<Vec<_>>().join(" "))
    };
    let models: Vec<String> = idx.models_in(&path, &std::fs::read_to_string(&path).unwrap()).iter().map(shown).collect();
    assert_eq!(
        models,
        [
            "Old SQLAlchemy olds id:Int#! name:Str owner_id:Int?->users.id on:Bool made_at:DateTime?!",
            "New SQLAlchemy news id:Int#! title:Str note:Str?",
            "Hero SQLModel  id:Int?#! name:Str team_id:Int?->team.id",
        ]
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn examples_of_rest_framework() {
    let root = project(
        "drfexample",
        &[
            ("shop/urls.py", "from rest_framework.routers import DefaultRouter\nfrom .views import ItemViewSet\nrouter = DefaultRouter()\nrouter.register(\"items\", ItemViewSet)\nurlpatterns = router.urls\n"),
            ("shop/views.py", "from rest_framework import viewsets\nfrom .serializers import ItemSerializer\n\n\nclass ItemViewSet(viewsets.ModelViewSet):\n    queryset = Item.objects.all()\n    serializer_class = ItemSerializer\n"),
            ("shop/serializers.py", "from rest_framework import serializers\nfrom .models import Item\n\n\nclass ItemSerializer(serializers.ModelSerializer):\n    total = serializers.SerializerMethodField()\n    note = serializers.CharField(max_length=4)\n\n    class Meta:\n        model = Item\n        fields = [\"id\", \"name\", \"size\", \"owner\", \"at\", \"total\", \"note\"]\n"),
            ("shop/models.py", "from django.db import models\n\n\nclass Size(models.TextChoices):\n    S = \"s\", \"Small\"\n\n\nclass Item(models.Model):\n    name = models.CharField(max_length=80)\n    size = models.CharField(max_length=1, choices=Size.choices, default=Size.S)\n    owner = models.ForeignKey(\"auth.User\", on_delete=models.CASCADE)\n    at = models.DateTimeField(auto_now_add=True)\n    hidden = models.TextField()\n"),
        ],
    );
    let idx = Index::scan(&root);
    let e = idx.example(idx.routes.iter().find(|r| r.path == "/items/").unwrap(), "POST");
    assert_eq!(e.json.unwrap().to_string(), r#"{"name":"string","size":"s","owner":1,"note":"stri"}"#);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn the_page_that_shows_a_template() {
    let root = project(
        "pageof",
        &[
            ("templates/list.html", "<p>\n"),
            ("templates/item.html", "<p>\n"),
            ("templates/none.html", "<p>\n"),
            ("app.py", "from flask import Flask, render_template\n\napp = Flask(__name__)\n\n\n@app.route(\"/\")\ndef home():\n    return \"\"\n\n\n@app.route(\"/items\")\ndef items():\n    return render_template(\"list.html\")\n\n\n@app.route(\"/items/<int:n>\")\ndef item(n):\n    return render_template(\"item.html\")\n"),
        ],
    );
    let idx = Index::scan(&root);
    let of = |t: &str| idx.page_of(&root.join("templates").join(t)).map(|r| r.path.as_str());
    assert_eq!([of("list.html"), of("item.html"), of("none.html")], [Some("/items"), None, None]);
    let _ = std::fs::remove_dir_all(&root);
}
