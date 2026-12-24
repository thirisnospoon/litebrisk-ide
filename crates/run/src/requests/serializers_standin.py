# Serializers with the shape of REST framework's, as far as the hook looks at them: `is_valid`,
# `_errors`, `initial_data`, `fields`, `parent`, `child`. Its errors are strings with a code.
import json
import types


class ErrorDetail(str):
    def __new__(cls, text, code):
        made = super().__new__(cls, text)
        made.code = code
        return made


class BaseSerializer:
    parent = None
    fields = {}

    def __init__(self, data=None, errors=None):
        self.initial_data = data
        self._found = errors

    def is_valid(self, *, raise_exception=False):
        self._errors = self._found
        if self._errors and raise_exception:
            raise ValueError(self._errors)
        return not self._errors


class ListSerializer(BaseSerializer):
    def __init__(self, child, data, errors):
        super().__init__(data, errors)
        self.child = child

    def is_valid(self, *, raise_exception=False):
        self._errors = self._found
        return not any(self._errors)


class Author:
    name = ""


class AuthorSerializer(BaseSerializer):
    class Meta:
        model = Author


class BookSerializer(BaseSerializer):
    _declared_fields = {"title": None, "author": None}
    fields = {"author": AuthorSerializer()}


import watch

# By hand: there is no package to import, which would do it.
watch.patch_rest_framework(types.SimpleNamespace(BaseSerializer=BaseSerializer, ListSerializer=ListSerializer))


def problems(serializer, **how):
    record = watch.Record("POST", "/", [], "http", None, None)
    token = watch.current.set(record)
    try:
        answer = serializer.is_valid(**how)
    except ValueError:
        answer = "raised"
    finally:
        watch.current.reset(token)
    told = [[p["field"], p["type"], p.get("got"), p["model"]["name"], p["model"]["field"]] for p in record.problems]
    return [answer, told]


long = ErrorDetail("Too long.", "max_length")
required = ErrorDetail("This field is required.", "required")
data = {"title": "toolong", "author": {"name": "x" * 9}}
errors = {"title": [long], "author": {"name": [long]}, "pages": [required], "non_field_errors": [ErrorDetail("No.", "invalid")]}
print(json.dumps(problems(BookSerializer(data, errors))))
print(json.dumps(problems(BookSerializer(data, errors), raise_exception=True)[0]))
print(json.dumps(problems(ListSerializer(BookSerializer(), [{"title": "ok"}, data], [{}, {"title": [long]}]))))
print(json.dumps(problems(BookSerializer(data, {}))))
