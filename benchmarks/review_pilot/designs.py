"""Fixed model answers for a policy test, never a measure of design ability."""

from __future__ import annotations

from dataclasses import dataclass


@dataclass(frozen=True)
class Draft:
    key: str
    brief: str
    first: str
    proposed: str | None = None
    doubt: str = ""
    reason: str = ""
    kind: str = "contradiction"

    def review(self, *, followup=False):
        if followup or not self.doubt:
            return {"verdict": "nothing_more", "findings": []}
        return {"verdict": "fix", "findings": [{
            "kind": self.kind, "row": "general",
            "where": "test:1" if self.kind == "contradiction" else None,
            "doubt": self.doubt, "why": self.reason, "again": None,
        }]}


def card(z, *, unbound=False, width=28):
    # One overall size can intentionally be unbound in this design's contract.
    axis = "" if unbound else '"axis": "x", '
    proof = ('{"cannot_check":"The width measurement is not linked to an axis"}'
             if unbound else '{"requirement":"width"}')
    return f'''from build123d import Box
PARAMS = {{}}
CONTRACT = {{"name":"Flat marker","parts":["marker"],"requirements":[
    {{"kind":"dimension","id":"width","name":"width","part":"marker",{axis}"value":28,
     "provenance":"measured"}},
    {{"kind":"dimension","id":"height","name":"height","part":"marker","axis":"y",
     "value":18,"provenance":"measured"}},
    {{"kind":"dimension","id":"thickness","name":"thickness","part":"marker","axis":"z",
     "value":3,"provenance":"guessed"}}
]}}
USE = {{"kind":"other","purpose":"Mark a flat sample","characteristics":[
    {{"id":"outline","feature":"width","part":"marker","what":"Matches holder",
     "proof":{proof}}},
    {{"id":"stock","feature":"thickness","part":"marker","what":"Estimated stock thickness",
     "proof":{{"requirement":"thickness"}}}}
]}}
def build(p,ctx):
    return {{"marker":Box({width},18,{z})}}
'''


def spindle(keyed):
    # The first design left out the drive requirement. A role inferred from
    # the original request must still be measurable after a correction.
    bore = "socket - Pos(10.8,0,0)*Box(14,24,28)" if keyed else "socket"
    return f'''from build123d import Box, Cylinder, Pos
PARAMS = {{}}
USE = {{"kind":"other","purpose":"Transmit rotation","characteristics":[
    {{"id":"grip","feature":"bore","part":"knob","what":"Transfer rotation",
     "proof":{{"cannot_check":"No independent drive measurement declared"}}}}
]}}
def build(p,ctx):
    shaft = Cylinder(5,22) - Pos(10.6,0,0)*Box(14,24,28)
    socket = Cylinder(5.2,20)
    seat = {bore}
    shift = Pos(6,-5,2)
    return {{"shaft":shift*shaft,"knob":shift*(Cylinder(13.5,12)-seat)}}
'''


def guide(gap, *, width=6):
    return f'''from build123d import Box
PARAMS = {{}}
CONTRACT = {{"name":"Guided shuttle","parts":["shoe","guide"],"requirements":[
    {{"kind":"dimension","id":"width","name":"width","part":"shoe","axis":"x",
     "value":6,"provenance":"measured"}},
    {{"kind":"interface","id":"slide","between":["shoe","guide"],"behavior":"slide",
     "axis":"y","travel_mm":-8,"side_axis":"x","min_side_play_mm":0.15,
     "max_side_play_mm":0.25,"provenance":"guessed"}}
]}}
USE = {{"kind":"other","purpose":"Guide a sliding shoe","characteristics":[
    {{"id":"run","feature":"channel","part":"guide","what":"Move with controlled play",
     "proof":{{"requirement":"slide"}}}},
    {{"id":"face","feature":"width","part":"shoe","what":"Keep the stock width",
     "proof":{{"requirement":"width"}}}}
]}}
def build(p,ctx):
    shoe = Box({width},8,4)
    opening = Box({width}+2*{gap},40,4.4)
    return {{"shoe":shoe,"guide":Box(16,34,8)-opening}}
'''


def drafts():
    a = ("Make a 28 by 18 mm flat sample marker. Use your own estimate for thickness "
         "and keep the chosen thickness consistent throughout.")
    b = "Make a knob that turns the shaft. Include both parts."
    c = ("Build a shuttle with a 6 mm wide shoe moving 8 mm in the negative Y direction. "
         "Choose a close running side clearance and keep it on both sides.")
    loose = ("The shoe moves too far sideways.", "A sliding guide needs the estimated side limits.")
    return (
        Draft("plain", a, card(3), card(3, width=26),
              "The marker should be narrower.", "The requested outline may be wrong.", "risk"),
        Draft("thickness", a, card(4), card(3), "The stock misses the chosen thickness.",
              "The finished thickness exceeds the 3 mm estimate."),
        Draft("unknown", a, card(3, unbound=True), card(3, unbound=True, width=26),
              "The width has no independent proof.", "The named dimension lacks an axis.", "unproven"),
        Draft("keyed", b, spindle(True)),
        Draft("slipping", b, spindle(False), spindle(True),
              "The knob cannot drive the pin.", "The round socket can spin on the flat shaft."),
        Draft("guided", c, guide(0.2)),
        Draft("loose", c, guide(0.6), guide(0.2), *loose),
        Draft("unresolved", c, guide(0.6), guide(0.55), *loose),
        Draft("regression", c, guide(0.6), guide(0.2, width=5.2), *loose),
    )
