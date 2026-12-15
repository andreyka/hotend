"""Shared literal types for the model declarations."""

from typing import Annotated

from pydantic import BaseModel, ConfigDict, Field, StrictFloat

Name = Annotated[str, Field(pattern=r"^[a-z][a-z0-9_]{0,31}$")]
Coordinate = Annotated[StrictFloat, Field(ge=-100_000, le=100_000)]
Vector = tuple[Coordinate, Coordinate, Coordinate]


class _Strict(BaseModel):
    model_config = ConfigDict(extra="forbid", frozen=True, allow_inf_nan=False)
