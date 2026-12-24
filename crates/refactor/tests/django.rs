//! Rename and Change Signature in a small project on the real Django, Django REST framework
//! and pandas: the project gives the same results before and after, and no file of a library
//! is changed. The ty server answers about types, as in the editor.
//!
//! ```text
//! LITEBRISK_IDE_TEST_DJANGO=C:\venv\Scripts\python.exe LITEBRISK_IDE_TEST_TY=C:\tools\ty.exe cargo test -p refactor --test django -- --ignored --nocapture
//! ```

use futures::executor::block_on;
use refactor::{changes, edits, write, Finder, FuncId, Project, Target, Types, Use, Why};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

const FILES: &[(&str, &str)] = &[
    ("shop/__init__.py", ""),
    (
        "shop/models.py",
        "from django.db import models


class Person(models.Model):
    name = models.CharField(max_length=50, choices=[('ann', 'Ann'), ('bob', 'Bob')])
    boss = models.ForeignKey('self', null=True, related_name='staff', on_delete=models.CASCADE)

    class Meta:
        ordering = ['-name']
        constraints = [models.UniqueConstraint(fields=['name'], name='one_name')]

    def shout(self):
        return self.name.upper()

    def save(self, *args, **kwargs):
        self.name = self.name.strip()
        super().save(*args, **kwargs)


class Book(models.Model):
    title = models.CharField(max_length=50)
    author = models.ForeignKey(Person, related_name='books', on_delete=models.CASCADE)
",
    ),
    (
        "shop/api.py",
        "from rest_framework import serializers

from .models import Book, Person


class PersonSerializer(serializers.ModelSerializer):
    class Meta:
        model = Person
        fields = ['name', 'shout']

    def to_representation(self, instance):
        return super().to_representation(instance)


class BookSerializer(serializers.ModelSerializer):
    by = serializers.CharField(source='author.name')

    class Meta:
        model = Book
        fields = ['title', 'by']
",
    ),
    ("shop/migrations/0001_initial.py", "OLD = ('name', 'CharField')\n"),
    ("shop/templates/person.html", "{% for p in people %}{{ p.name|upper }} {{ p.get_name_display }} {{ p.shout }}; {% endfor %}the p.name\n"),
    ("shop/frames.py", "import pandas as pd\n\n\nclass Frame(pd.DataFrame):\n    def head(self, n=5):\n        return super().head(n)\n\n\nprint(Frame({'name': [1, 2]}).head(1).shape)\n"),
    (
        "run.py",
        "import django
from django.conf import settings

settings.configure(
    INSTALLED_APPS=['shop'],
    DATABASES={'default': {'ENGINE': 'django.db.backends.sqlite3', 'NAME': ':memory:'}},
    MIGRATION_MODULES={'shop': None},
    TEMPLATES=[{'BACKEND': 'django.template.backends.django.DjangoTemplates', 'APP_DIRS': True}],
    DEFAULT_AUTO_FIELD='django.db.models.AutoField',
)
django.setup()

from django.core.management import call_command
from django.db.models import F, Q
from django.template.loader import render_to_string

import shop.frames
from shop.api import BookSerializer, PersonSerializer
from shop.models import Book, Person

call_command('migrate', run_syncdb=True, verbosity=0)
ann = Person.objects.create(name='ann ')
bob = Person(name='bob', boss=ann)
bob.save()
Book.objects.create(title='one', author=bob)
people = Person.objects.all()
print([p.pk for p in people], [p.pk for p in Person.objects.order_by('name')])
print(Person.objects.filter(name='ann').count(), Person.objects.exclude(pk=9).filter(name__icontains='B').count())
print(people.filter(boss__name='ann').count(), Book.objects.filter(author__name__startswith='b').count())
print(people.filter(Q(name='ann') | Q(name__endswith='b')).count(), people.filter(name=F('name')).count())
print([row['name'] for row in people.values('name')], list(ann.staff.values_list('name', flat=True)))
print(bob.get_name_display(), getattr(bob, 'name'), bob.shout())
print(list(PersonSerializer(bob).data.values()), BookSerializer(Book.objects.get()).data)
print(render_to_string('person.html', {'people': people}))
",
    ),
];

struct Trial {
    root: PathBuf,
    files: Vec<String>,
    python: PathBuf,
    types: Arc<lsp::Server>,
}

impl Trial {
    fn write(&self) {
        for (f, text) in FILES {
            let path = self.root.join(f);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
    }

    fn project(&self) -> Project {
        Project::new(&self.root, &self.files, &[], Vec::new(), None, Arc::default())
    }

    fn read(&self, f: &str) -> String {
        std::fs::read_to_string(self.root.join(f)).unwrap()
    }

    /// What the project prints.
    fn run(&self) -> String {
        // No bytecode: the environment is not ours, and a file may keep its size and time.
        let out = Command::new(&self.python).arg("run.py").current_dir(&self.root).env("PYTHONDONTWRITEBYTECODE", "1").env("PYTHONIOENCODING", "utf-8").output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n")
    }

    /// Renames with every place the preview offers but comments; the possible places by line.
    fn rename(&self, file: &str, mark: &str, new: &str) -> Vec<String> {
        let p = self.project();
        let f = p.file(&self.root.join(file)).unwrap();
        let finder = Finder { project: &p, types: Some(&self.types as &dyn Types) };
        let at = p.module(f).unwrap().text.find(mark).unwrap();
        let target = block_on(finder.target(f, at)).unwrap();
        let uses: Vec<Use> = block_on(finder.find(&target, true)).uses.into_iter().filter(|u| u.why != Some(Why::Text)).collect();
        let place = |u: &Use| format!("{}:{}", p.rel(u.file), p.module(u.file).unwrap().pos(u.range.start).line + 1);
        let maybe = uses.iter().filter(|u| u.why.is_some()).map(place).collect();
        let changes = changes(&p, &edits(&uses, target.name(), new)).unwrap();
        assert!(changes.iter().all(|c| c.path.starts_with(&self.root)), "a file outside of the project");
        assert!(write(&changes, |_, _| {}).is_ok());
        maybe
    }

    /// The notes about places that a new signature leaves.
    fn signature(&self, file: &str, mark: &str, new: &str) -> Vec<String> {
        let p = self.project();
        let file = p.file(&self.root.join(file)).unwrap();
        let at = p.module(file).unwrap().text.find(mark).unwrap();
        let finder = Finder { project: &p, types: Some(&self.types as &dyn Types) };
        let id = FuncId { file, at };
        let (group, _) = finder.signature_group(id, true).unwrap();
        let done = block_on(finder.change_signature(id, &group, &syntax::signature::parse_signature(new).unwrap(), false)).unwrap();
        assert!(done.changes.iter().all(|c| c.path.starts_with(&self.root)), "a file outside of the project");
        done.left.into_iter().map(|l| l.why).collect()
    }
}

#[test]
#[ignore = "needs Django, Django REST framework, pandas and ty"]
fn django() {
    let var = |n: &str| PathBuf::from(std::env::var_os(n).unwrap_or_else(|| panic!("{n}")));
    let (python, ty) = (var("LITEBRISK_IDE_TEST_DJANGO"), var("LITEBRISK_IDE_TEST_TY"));
    let root = std::env::temp_dir().join(format!("litebrisk-refactor-django-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let start = |root: &Path| lsp::Server::start(&ty, root, Some(&python), Default::default()).unwrap();
    let mut t = Trial { types: Arc::new(start(&root)), files: FILES.iter().map(|f| f.0.to_string()).collect(), root: root.clone(), python: python.clone() };
    // Files are made before the server reads the folder, and again after each rename.
    let again = |t: &mut Trial| {
        t.write();
        t.types = Arc::new(start(&t.root));
    };

    again(&mut t);
    let before = t.run();
    println!("{before}");
    let maybe = t.rename("shop/models.py", "name = models", "title_name");
    println!("field: possible {maybe:?}");
    assert_eq!(t.run(), before);
    let left: Vec<String> = FILES.iter().filter(|f| f.0 != "shop/frames.py").flat_map(|f| t.read(f.0).lines().filter(|l| l.contains("'name'") || l.contains("name__") && !l.contains("title_name__")).map(str::to_string).collect::<Vec<_>>()).collect();
    assert_eq!(left, ["OLD = ('name', 'CharField')"]);
    assert!(t.read("shop/templates/person.html").ends_with("the p.name\n") && t.read("shop/models.py").contains("name='one_name'"));

    again(&mut t);
    println!("method: possible {:?}", t.rename("shop/models.py", "shout(self)", "loud"));
    assert_eq!(t.run(), before);
    assert!(t.read("shop/templates/person.html").contains("{{ p.loud }}") && t.read("shop/api.py").contains("['name', 'loud']"));

    again(&mut t);
    for (file, mark, new, warned) in [
        ("shop/models.py", "save(self", "self, force, *args, **kwargs", "overrides 'Model.save' of a library"),
        ("shop/api.py", "to_representation(self", "self, extra, instance", "of a library"),
        ("shop/frames.py", "head(self", "self, count=5", "overrides 'NDFrame.head' of a library"),
    ] {
        let left = t.signature(file, mark, new);
        println!("{mark}: {left:?}");
        assert!(left.iter().any(|w| w.contains(warned)), "{left:?}");
    }
    // One more parameter with a default does not disturb the library.
    let left = t.signature("shop/api.py", "to_representation(self", "self, instance, extra=1");
    assert!(!left.iter().any(|w| w.contains("library")), "{left:?}");

    let p = t.project();
    let finder = Finder { project: &p, types: Some(&t.types as &dyn Types) };
    let at = |f: &str, mark: &str| {
        let file = p.file(&t.root.join(f)).unwrap();
        (file, p.module(file).unwrap().text.find(mark).unwrap())
    };
    let (f, b) = at("shop/models.py", "save(self");
    let target = block_on(finder.target(f, b)).unwrap();
    assert_eq!(block_on(finder.relatives(&target)).libraries, ["Model"]);
    let (f, b) = at("run.py", "render_to_string('");
    assert!(matches!(block_on(finder.target(f, b)), Some(Target::Library(_))));
    drop(t);
    let _ = std::fs::remove_dir_all(root);
}
