from dataclasses import make_dataclass, field, asdict, dataclass
import dataclasses

Point = make_dataclass("Point", ["x", ("y", int), ("z", int, 5), ("tags", list, field(default_factory=list))],
                       namespace={"total": lambda self: self.x + self.y + self.z})
p = Point(1, 2)
print(p, p.total(), asdict(p), p == Point(1, 2))


@dataclass
class Base:
    a: int


Child = dataclasses.make_dataclass("Child", [("b", str, "s")], bases=(Base,), frozen=False, order=True)
print(Child(1), Child(1) < Child(2), isinstance(Child(3), Base))
