"""An environment a test owns: the variables and the files a configuration is resolved against."""

from __future__ import annotations

from dataclasses import dataclass, field
from typing import TYPE_CHECKING

from ostrel.config import Environment

if TYPE_CHECKING:
    from pathlib import Path


@dataclass
class FakeEnvironment:
    variables: dict[str, str] = field(default_factory=dict)
    files: dict[str, str] = field(default_factory=dict)
    unreadable: set[str] = field(default_factory=set)

    def with_variable(self, name: str, value: str) -> FakeEnvironment:
        self.variables[name] = value
        return self

    def with_file(self, path: str, contents: str) -> FakeEnvironment:
        self.files[path] = contents
        return self

    def environment(self) -> Environment:
        def read_file(path: Path) -> str:
            if str(path) in self.unreadable:
                raise PermissionError(13, "Permission denied", str(path))
            if str(path) not in self.files:
                raise FileNotFoundError(2, "No such file or directory", str(path))
            return self.files[str(path)]

        return Environment(
            var=self.variables.get,
            file_exists=lambda path: str(path) in self.files,
            read_file=read_file,
        )
