use super::*;

/// A project in a folder of its own. `LITEBRISK_IDE_ENTITY_OUT` names a folder to keep the
/// projects in, with their plans applied, to run what was made.
fn project(name: &str, files: &[(&str, &str)]) -> (PathBuf, Index) {
    let base = std::env::var_os("LITEBRISK_IDE_ENTITY_OUT").map(PathBuf::from).unwrap_or_else(|| std::env::temp_dir().join(format!("litebrisk-entity-{}", std::process::id())));
    let root = base.join(format!("Проєкт {name}"));
    let _ = std::fs::remove_dir_all(&root);
    for (rel, text) in files {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }
    let idx = Index::scan(&root);
    (root, idx)
}

/// The plan's files by their path in the project, written there when the projects are kept.
fn applied(root: &Path, plan: &Plan) -> BTreeMap<String, String> {
    let keep = std::env::var_os("LITEBRISK_IDE_ENTITY_OUT").is_some();
    let mut out = BTreeMap::new();
    for f in &plan.files {
        if keep {
            std::fs::create_dir_all(f.path.parent().unwrap()).unwrap();
            std::fs::write(&f.path, &f.after).unwrap();
        }
        out.insert(f.path.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/"), f.after.clone());
    }
    if !keep {
        let _ = std::fs::remove_dir_all(root);
    }
    out
}

const DB: &str = "from sqlalchemy import create_engine\nfrom sqlalchemy.orm import DeclarativeBase, sessionmaker\n\nengine = create_engine(\"sqlite:///./app.db\")\nSessionLocal = sessionmaker(engine)\n\n\nclass Base(DeclarativeBase):\n    pass\n\n\ndef get_db():\n    db = SessionLocal()\n    try:\n        yield db\n    finally:\n        db.close()\n";

const MODELS: &str = "import enum\nfrom datetime import datetime\nfrom decimal import Decimal\n\nfrom sqlalchemy import ForeignKey, String, func\nfrom sqlalchemy.orm import Mapped, mapped_column\n\nfrom .database import Base\n\n\nclass Status(enum.Enum):\n    NEW = \"new\"\n    PAID = \"paid\"\n\n\nclass User(Base):\n    __tablename__ = \"users\"\n    id: Mapped[int] = mapped_column(primary_key=True)\n    password_hash: Mapped[str]\n\n\nclass OrderItem(Base):\n    __tablename__ = \"order_items\"\n    id: Mapped[int] = mapped_column(primary_key=True)\n    title: Mapped[str] = mapped_column(String(5), unique=True)\n    price: Mapped[Decimal]\n    note: Mapped[str | None]\n    count: Mapped[int] = mapped_column(default=1, index=True)\n    api_token: Mapped[str] = mapped_column(String(40), default=\"\")\n    user_id: Mapped[int] = mapped_column(ForeignKey(\"users.id\", ondelete=\"CASCADE\"))\n    created_at: Mapped[datetime] = mapped_column(server_default=func.now())\n\n\nclass Bill(Base):\n    __tablename__ = \"bills\"\n    id: Mapped[int] = mapped_column(primary_key=True)\n    status: Mapped[Status] = mapped_column(default=Status.NEW)\n";

#[test]
fn a_flat_fastapi_application() {
    let main = "from fastapi import FastAPI\n\nfrom .database import get_db\n\napp = FastAPI()\n\n\n@app.get(\"/\")\ndef home():\n    return {}\n";
    let (root, idx) = project("flat", &[("app/__init__.py", ""), ("app/database.py", DB), ("app/models.py", MODELS), ("app/main.py", main), ("alembic/versions/ab12_users.py", "\"\"\"x\"\"\"\nrevision: str = \"ab12\"\ndown_revision: str | None = None\n")]);
    let plan = idx.entity(&root.join("app/models.py"), "OrderItem").unwrap();
    let bill = idx.entity(&root.join("app/models.py"), "Bill").unwrap();
    let files = applied(&root, &plan);
    let names: Vec<&str> = files.keys().map(String::as_str).collect();
    let migration = names[0];
    assert!(migration.starts_with("alembic/versions/") && migration.ends_with("_create_order_items.py"), "{names:?}");
    assert_eq!(names[1..], ["app/main.py", "app/routers/__init__.py", "app/routers/order_items.py", "app/schemas.py", "tests/test_order_items.py"]);
    assert!(files["app/main.py"].contains("app = FastAPI()\napp.include_router(order_items.router)\n"), "{}", files["app/main.py"]);
    assert!(files["app/main.py"].contains("from .routers import order_items\n"));
    let s = &files["app/schemas.py"];
    assert!(s.contains("class OrderItemCreate(BaseModel):\n    title: str = Field(max_length=5)\n    price: Decimal\n    note: str | None = None\n    count: int = 1\n"), "{s}");
    let read = s.split("class OrderItemRead").nth(1).unwrap();
    assert!(read.contains("from_attributes=True") && read.contains("created_at: datetime") && !read.contains("api_token"), "{read}");
    let r = &files["app/routers/order_items.py"];
    assert!(r.contains("router = APIRouter(prefix=\"/order-items\", tags=[\"order_items\"])") && r.contains("from ..database import get_db\n") && r.contains("except IntegrityError"), "{r}");
    let m = &files[migration];
    assert!(m.contains("down_revision = \"ab12\"") && m.contains("sa.ForeignKeyConstraint([\"user_id\"], [\"users.id\"], ondelete=\"CASCADE\")"), "{m}");
    assert!(m.contains("sa.Column(\"created_at\", sa.DateTime(), server_default=sa.func.now(), nullable=False)") && m.contains("op.create_index(op.f(\"ix_order_items_count\")"), "{m}");
    // The class of an enumeration is used, and its column is left to Alembic.
    let schemas = &bill.files.iter().find(|f| f.part == Part::Schemas).unwrap().after;
    assert!(schemas.contains("from .models import Status") && schemas.contains("status: Status | None = None"), "{schemas}");
    assert!(!bill.files.iter().any(|f| f.part == Part::Migration) && bill.notes.iter().any(|n| n.contains("status")));
}

#[test]
fn an_application_with_folders() {
    let users = "from fastapi import APIRouter\n\nfrom src.app.deps import SessionDep\n\nrouter = APIRouter()\n\n\n@router.get(\"/\")\nasync def users(session: SessionDep):\n    return []\n";
    let deps = "from collections.abc import AsyncGenerator\nfrom typing import Annotated\n\nfrom fastapi import Depends\nfrom sqlalchemy.ext.asyncio import AsyncSession, async_sessionmaker, create_async_engine\n\nengine = create_async_engine(\"sqlite+aiosqlite://\")\nmaker = async_sessionmaker(engine)\n\n\nasync def get_session() -> AsyncGenerator[AsyncSession, None]:\n    async with maker() as session:\n        yield session\n\n\nSessionDep = Annotated[AsyncSession, Depends(get_session)]\n";
    let base = "from sqlalchemy.orm import DeclarativeBase\n\n\nclass Base(DeclarativeBase):\n    pass\n";
    let tag = "from sqlalchemy import Column, String, BigInteger\n\nfrom src.app.models.base import Base\n\n\nclass Tag(Base):\n    __tablename__ = \"tags\"\n    slug = Column(String(30), primary_key=True)\n    size = Column(BigInteger, nullable=False)\n";
    let main = "from fastapi import FastAPI\n\nfrom src.app.api import users\n\n\ndef create_app():\n    app = FastAPI()\n    app.include_router(\n        users.router,\n        prefix=\"/v1/users\",\n        tags=[\"users\"],\n    )\n    return app\n";
    let (root, idx) = project(
        "folders",
        &[
            ("src/app/main.py", main),
            ("src/app/deps.py", deps),
            ("src/app/api/__init__.py", ""),
            ("src/app/api/users.py", users),
            ("src/app/models/__init__.py", "from .tag import Tag\n"),
            ("src/app/models/base.py", base),
            ("src/app/models/tag.py", tag),
            ("src/app/schemas/__init__.py", "from .user import UserOut\n"),
            ("src/app/schemas/user.py", "from pydantic import BaseModel\n\n\nclass UserOut(BaseModel):\n    id: int\n"),
            ("tests/test_users.py", "def test_x():\n    pass\n"),
        ],
    );
    let plan = idx.entity(&root.join("src/app/models/tag.py"), "Tag").unwrap();
    let files = applied(&root, &plan);
    let names: Vec<&str> = files.keys().map(String::as_str).collect();
    assert_eq!(names, ["src/app/api/tags.py", "src/app/main.py", "src/app/schemas/__init__.py", "src/app/schemas/tag.py", "tests/test_tags.py"]);
    let main = &files["src/app/main.py"];
    assert!(main.contains("    )\n    app.include_router(tags.router, prefix=\"/v1/tags\", tags=[\"tags\"])\n    return app"), "{main}");
    assert!(main.contains("from src.app.api import tags, users\n"), "{main}");
    let r = &files["src/app/api/tags.py"];
    assert!(r.contains("router = APIRouter()\n") && r.contains("async def create_tag(data: TagCreate, session: SessionDep):") && r.contains("await session.commit()"), "{r}");
    assert!(r.contains("tag_id: str") && r.contains("order_by(Tag.slug)") && r.contains("from src.app.deps import SessionDep"), "{r}");
    assert!(files["src/app/schemas/tag.py"].contains("class TagOut(BaseModel)"));
    assert!(files["src/app/schemas/__init__.py"].contains("from .tag import TagCreate, TagOut, TagUpdate"), "{}", files["src/app/schemas/__init__.py"]);
    assert!(files["tests/test_tags.py"].contains("client.app.url_path_for"), "{}", files["tests/test_tags.py"]);
    assert!(plan.notes.iter().any(|n| n.contains("Alembic")));
}

#[test]
fn a_table_of_sqlmodel() {
    let hero = "from sqlmodel import Field, SQLModel\n\n\nclass Hero(SQLModel, table=True):\n    id: int | None = Field(default=None, primary_key=True)\n    name: str = Field(index=True)\n    age: int | None = None\n";
    let main = "from fastapi import Depends, FastAPI\nfrom sqlmodel import Session, create_engine\n\nengine = create_engine(\"sqlite://\")\n\n\ndef get_session():\n    with Session(engine) as session:\n        yield session\n\n\napp = FastAPI()\n";
    let (root, idx) = project("sqlmodel", &[("models.py", hero), ("main.py", main)]);
    let plan = idx.entity(&root.join("models.py"), "Hero").unwrap();
    let files = applied(&root, &plan);
    assert_eq!(files.keys().map(String::as_str).collect::<Vec<_>>(), ["main.py", "models.py", "routers/heroes.py", "tests/test_heroes.py"]);
    let m = &files["models.py"];
    assert!(m.contains("class HeroCreate(SQLModel):\n    name: str\n    age: int | None = None\n") && m.contains("class HeroRead(SQLModel):\n    id: int\n"), "{m}");
}

const SETTINGS: &str = "SECRET_KEY = \"test\"\nDEBUG = True\nROOT_URLCONF = \"site1.urls\"\nINSTALLED_APPS = [\"django.contrib.contenttypes\", \"django.contrib.auth\", \"shop\"]\nDATABASES = {\"default\": {\"ENGINE\": \"django.db.backends.sqlite3\", \"NAME\": \":memory:\"}}\nDEFAULT_AUTO_FIELD = \"django.db.models.BigAutoField\"\nUSE_TZ = True\n";
const SHOP: &str = "from django.db import models\n\n\nclass Product(models.Model):\n    class Size(models.TextChoices):\n        SMALL = \"s\", \"Small\"\n        LARGE = \"l\", \"Large\"\n\n    title = models.CharField(max_length=4)\n    size = models.CharField(max_length=1, choices=Size.choices)\n    price = models.DecimalField(max_digits=8, decimal_places=2)\n    note = models.TextField(blank=True)\n    created = models.DateTimeField(auto_now_add=True)\n\n\nclass Review(models.Model):\n    product = models.ForeignKey(Product, on_delete=models.CASCADE)\n    text = models.TextField()\n";
const MANAGE: &str = "import os\nimport sys\n\nif __name__ == \"__main__\":\n    os.environ.setdefault(\"DJANGO_SETTINGS_MODULE\", \"site1.settings\")\n    from django.core.management import execute_from_command_line\n\n    execute_from_command_line(sys.argv)\n";

#[test]
fn a_django_application() {
    let urls = "from django.urls import path\n\nurlpatterns = []\n";
    let (root, idx) = project("django", &[("manage.py", MANAGE), ("site1/__init__.py", ""), ("site1/settings.py", SETTINGS), ("site1/urls.py", urls), ("shop/__init__.py", ""), ("shop/models.py", SHOP), ("shop/tests.py", "from django.test import TestCase\n\n# Create your tests here.\n"), ("shop/views.py", "from django.shortcuts import render\n")]);
    let review = idx.entity(&root.join("shop/models.py"), "Review").unwrap();
    let plan = idx.entity(&root.join("shop/models.py"), "Product").unwrap();
    assert_eq!(plan.django_app.as_deref(), Some("shop"));
    let files = applied(&root, &plan);
    assert_eq!(files.keys().map(String::as_str).collect::<Vec<_>>(), ["shop/forms.py", "shop/tests.py", "shop/urls.py", "shop/views.py", "site1/urls.py"]);
    assert!(files["shop/forms.py"].contains("fields = [\"title\", \"size\", \"price\", \"note\"]"), "{}", files["shop/forms.py"]);
    assert_eq!(files["site1/urls.py"], "from django.urls import include, path\n\nurlpatterns = [\n    path(\"shop/\", include(\"shop.urls\")),\n]\n");
    assert!(files["shop/urls.py"].contains("path(\"products/<int:pk>/\", product_detail, name=\"product_detail\")"), "{}", files["shop/urls.py"]);
    assert!(files["shop/views.py"].starts_with("from django.shortcuts import get_object_or_404, render\n") || files["shop/views.py"].contains("import get_object_or_404"), "{}", files["shop/views.py"]);
    let t = &files["shop/tests.py"];
    assert!(t.contains("\"title\": \"stri\"") && t.contains("\"size\": \"s\"") && !t.contains("Create your tests"), "{t}");
    // A link to another object: the test does not make one.
    let t = &review.files.iter().find(|f| f.part == Part::Tests).unwrap().after;
    assert!(t.contains("test_empty_list") && !t.contains("def create"), "{t}");
}

#[test]
fn a_view_set_of_rest_framework() {
    let views = "from rest_framework import viewsets\n\nfrom . import models\n\n\nclass ReviewViewSet(viewsets.ModelViewSet):\n    queryset = models.Review.objects.all()\n";
    let urls = "from django.urls import include, path\nfrom rest_framework.routers import DefaultRouter\n\nfrom shop import views\n\nrouter = DefaultRouter()\nrouter.register(\"reviews\", views.ReviewViewSet)\n\nurlpatterns = [path(\"api/\", include(router.urls))]\n";
    let (root, idx) = project("drf", &[("manage.py", MANAGE), ("site1/settings.py", SETTINGS), ("site1/urls.py", urls), ("shop/__init__.py", ""), ("shop/models.py", SHOP), ("shop/views.py", views)]);
    let plan = idx.entity(&root.join("shop/models.py"), "Product").unwrap();
    let files = applied(&root, &plan);
    assert_eq!(files.keys().map(String::as_str).collect::<Vec<_>>(), ["shop/serializers.py", "shop/tests.py", "shop/views.py", "site1/urls.py"]);
    assert!(files["site1/urls.py"].contains("router.register(\"reviews\", views.ReviewViewSet)\nrouter.register(\"products\", views.ProductViewSet)\n"), "{}", files["site1/urls.py"]);
    assert!(files["shop/serializers.py"].contains("read_only_fields = [\"created\"]"), "{}", files["shop/serializers.py"]);
    assert!(files["shop/tests.py"].contains("reverse(\"product-detail\""), "{}", files["shop/tests.py"]);
}

#[test]
fn what_no_entity_is_made_from() {
    let (root, idx) = project("none", &[("models.py", "from pydantic import BaseModel\nfrom sqlalchemy.orm import Mapped, mapped_column\n\n\nclass A(BaseModel):\n    x: int\n\n\nclass T(Base):\n    __tablename__ = \"t\"\n    a: Mapped[int] = mapped_column(primary_key=True)\n    b: Mapped[int] = mapped_column(primary_key=True)\n\n\nclass U(Base):\n    __tablename__ = \"u\"\n    a: Mapped[int] = mapped_column(primary_key=True)\n")]);
    let e = |n: &str| idx.entity(&root.join("models.py"), n).unwrap_err();
    assert!(e("A").contains("not a model") && e("T").contains("primary key") && e("U").contains("FastAPI") && e("Z").contains("Z"));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn names_and_imports() {
    assert_eq!(["OrderItem", "HTTPRoute", "Tag2"].map(snake), ["order_item", "http_route", "tag2"]);
    assert_eq!(["city", "day", "box", "hero", "branch", "item"].map(plural), ["cities", "days", "boxes", "heroes", "branches", "items"]);
    assert_eq!(edit::import("\"\"\"Doc.\"\"\"\n\nx = 1\n", "a", "b"), "\"\"\"Doc.\"\"\"\nfrom a import b\n\nx = 1\n");
    assert_eq!(edit::import("x = 1\n", "a", ""), "import a\n\n\nx = 1\n");
    assert_eq!(edit::import("from a import (\n    c,\n)\nx = 1\n", "a", "b"), "from a import (\n    c,\n)\nfrom a import b\nx = 1\n");
    assert_eq!(edit::import("from a import b, d\n", "a", "c"), "from a import b, c, d\n");
}
