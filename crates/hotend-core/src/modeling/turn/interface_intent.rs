//! A hint for a missing test, never permission to change a design. Only the
//! maker's own prose reaches this classifier. Do not send it to the kernel.

#[derive(Default)]
pub(super) struct Hints {
    drive: bool,
    free: bool,
    ambiguous: bool,
}

impl Hints {
    pub(super) fn observe(&mut self, text: &str) {
        let words = text
            .split(|c: char| !c.is_ascii_alphabetic())
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>();
        let contains = |items: &[&str]| {
            items.iter().any(|phrase| {
                words
                    .windows(phrase.split_whitespace().count())
                    .any(|w| w.iter().copied().eq(phrase.split_whitespace()))
            })
        };
        // A prohibition can mention the exact action the maker wants to avoid.
        // "Prevent relative rotation" explicitly asks for a drive.
        let prohibition = words.iter().enumerate().any(|(i, word)| {
            matches!(*word, "prevent" | "prevents" | "preventing")
                && !words[i + 1..].starts_with(&["relative", "rotation"])
        });
        self.ambiguous |= prohibition
            || text.contains(['?', '？', '“', '”', '‘'])
            || text.contains("n't")
            || text.contains("n’t")
            || contains(&[
                "no",
                "not",
                "never",
                "cannot",
                "neither",
                "nor",
                "without",
                "avoid",
                "instead of",
                "rather than",
                "whether",
                "maybe",
                "might",
                "optional",
                "may",
                "glue",
                "adhesive",
                "press fit",
                "friction",
                "clamp",
                "set screw",
                "grub screw",
                "cross pin",
                "external hardware",
                "fastener",
                "bearing insert",
            ]);
        self.free |= contains(&[
            "spin freely",
            "spins freely",
            "rotate freely",
            "rotates freely",
            "turn freely",
            "turns freely",
            "free rotation",
            "free spinning",
            "rotate independently",
        ]);
        self.drive |= contains(&[
            "transmit torque",
            "transmits torque",
            "transfer torque",
            "transfers torque",
            "drive the shaft",
            "drives the shaft",
            "turn the shaft",
            "turns the shaft",
            "drive the knob",
            "drives the knob",
            "keyed drive",
            "positive drive",
            "rotate together",
            "turn together",
            "prevent relative rotation",
        ]);
    }

    pub(super) fn selected(self) -> Option<&'static str> {
        match (self.ambiguous, self.drive, self.free) {
            (false, true, false) => Some("drive"),
            (false, false, true) => Some("free_rotation"),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::DesignTurn;

    #[test]
    fn negated_and_uncertain_actions_do_not_trigger_a_repair() {
        for msg in [
            "The shaft cannot rotate freely inside the hub.",
            "It mustn't spin freely.",
            "The knob shouldn’t drive the shaft.",
            "No free rotation.",
            "Avoid a keyed drive.",
            "Build a joint without free rotation.",
            "Prevent free spinning.",
            "Use a bearing instead of a positive drive.",
            "Check whether they rotate together.",
            "It might transmit torque.",
            "Maybe make them turn together.",
            "The label says “rotate freely”.",
            "Let it spin freely.\nNo, keep it fixed.",
        ] {
            assert_eq!(DesignTurn::for_maker(msg).interface_intent, None, "{msg}");
        }
        assert_eq!(
            DesignTurn::for_maker("Prevent relative rotation.").interface_intent,
            Some("drive")
        );
    }

    #[test]
    fn only_specific_maker_intent_suggests_a_geometric_test() {
        let hint = |s| DesignTurn::for_maker(s).interface_intent;
        assert_eq!(hint("Make the knob turn the shaft."), Some("drive"));
        assert_eq!(hint("Let it spin freely."), Some("free_rotation"));
        for msg in [
            "Do not transmit torque.",
            "Make it rotate freely or drive the shaft.",
            "If the parts rotate together, stop.",
            "Use a set-screw to transmit torque.",
            "Turn the shaft?",
            "> transmit torque",
            "The label says \"rotate freely\".",
            "~~~\nrotate together\n~~~",
            "A free spinning bearing insert.",
        ] {
            assert_eq!(hint(msg), None, "{msg}");
        }
    }
}
