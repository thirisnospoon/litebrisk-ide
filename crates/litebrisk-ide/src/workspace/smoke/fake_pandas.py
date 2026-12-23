# A small stand-in for pandas in the smokes: tables, columns and groups with the few methods
# the smokes use, under the names the IDE looks for.


class _Index(list):
    names = [None]


class _ILoc:
    def __init__(self, t):
        self.t = t

    def __getitem__(self, key):
        rows, cols = key if isinstance(key, tuple) else (key, slice(None))
        return DataFrame({c: self.t.data[c][rows] for c in self.t.columns[cols]}, self.t.index[rows])


class DataFrame:
    def __init__(self, data, index=None):
        self.data = {c: list(v) for c, v in data.items()}
        self.columns = list(self.data)
        self.index = _Index(index if index is not None else range(len(next(iter(self.data.values()), []))))
        self.iloc = _ILoc(self)

    def __len__(self):
        return len(self.index)

    @property
    def shape(self):
        return len(self), len(self.columns)

    def itertuples(self, index=True, name=None):
        return zip(*(self.data[c] for c in self.columns)) if self.columns else iter([()] * len(self))

    def _rows(self, keep):
        return DataFrame({c: [self.data[c][i] for i in keep] for c in self.columns}, [self.index[i] for i in keep])

    def __getitem__(self, c):
        return Series(self.data[c], self.index, c)

    def query(self, text):
        return self._rows([i for i in range(len(self)) if eval(text, {}, {c: self.data[c][i] for c in self.columns})])

    def head(self, n=5):
        return self._rows(range(min(n, len(self))))

    def pipe(self, f):
        return f(self)

    def groupby(self, by):
        return DataFrameGroupBy(self, by)

    def to_csv(self, path):
        with open(path, "w", encoding="utf-8") as f:
            f.write(",".join(self.columns))


class Series:
    def __init__(self, values, index, name):
        self.values, self.index, self.name = list(values), _Index(index), name

    def __len__(self):
        return len(self.values)

    def to_frame(self, name=None):
        t = DataFrame({name or self.name or 0: self.values}, self.index)
        t.index.names = [getattr(self, "by", None)]
        return t


class DataFrameGroupBy:
    def __init__(self, t, by):
        self.t, self.by = t, by
        self.groups = {}
        for i, k in enumerate(t.data[by]):
            self.groups.setdefault(k, []).append(i)

    def size(self):
        s = Series([len(g) for g in self.groups.values()], list(self.groups), None)
        s.by = self.by
        return s

    def agg(self, how):
        data = {c: [{"sum": sum, "max": max}[f](self.t.data[c][i] for i in g) for g in self.groups.values()] for c, f in how.items()}
        t = DataFrame(data, list(self.groups))
        t.index.names = [self.by]
        return t
