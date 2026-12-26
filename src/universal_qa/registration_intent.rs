const MAX_GOAL_BYTES: usize = 512;

pub(crate) fn requested(goal: &str) -> bool {
    let trimmed = goal.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_GOAL_BYTES {
        return false;
    }

    let lower = trimmed.to_ascii_lowercase();
    let words: Vec<&str> = lower
        .split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .collect();
    if words.is_empty() {
        return false;
    }

    let words = strip_trailing_or_not(&words);
    if words.is_empty() {
        return false;
    }

    matches_verification_frame(words)
        || matches_question_frame(words)
        || matches_noun_check_frame(words)
}

fn strip_trailing_or_not<'a>(words: &'a [&'a str]) -> &'a [&'a str] {
    words
        .strip_suffix(&["or", "not"])
        .or_else(|| words.strip_suffix(&["or", "nto"]))
        .unwrap_or(words)
}

fn matches_verification_frame(words: &[&str]) -> bool {
    let words = words.strip_prefix(&["please"]).unwrap_or(words);
    let words = match words {
        ["can" | "could" | "would", "you", rest @ ..] => rest,
        _ => words,
    };
    let words = words.strip_prefix(&["please"]).unwrap_or(words);
    let words = match words {
        ["check" | "verify" | "test" | "validate", rest @ ..] => rest,
        _ => return false,
    };
    let words = match words {
        ["this" | "if" | "whether" | "that", rest @ ..] => rest,
        _ => words,
    };

    let (has_subject, words) = match words {
        ["can", "i" | "we", rest @ ..] | ["i" | "we", "can", rest @ ..] => (true, rest),
        ["can", "a", "user", rest @ ..] | ["a", "user", "can", rest @ ..] => (true, rest),
        ["can", "a", "new", "user", rest @ ..] | ["a", "new", "user", "can", rest @ ..] => {
            (true, rest)
        }
        ["can", "users", rest @ ..] | ["can", "new", "users", rest @ ..] => (true, rest),
        ["users", "can", rest @ ..] | ["new", "users", "can", rest @ ..] => (true, rest),
        _ => (false, words),
    };

    let words = match words {
        ["the" | "a", rest @ ..] => rest,
        _ => words,
    };

    let Some(tail) = strip_registration_target(words, has_subject) else {
        return false;
    };

    matches_optional_qualifier_and_status(tail)
}

fn matches_question_frame(words: &[&str]) -> bool {
    match words {
        ["is", rest @ ..] => {
            let rest = rest.strip_prefix(&["the"]).unwrap_or(rest);
            let Some(tail) = strip_registration_target(rest, false) else {
                return false;
            };
            let tail = strip_app_qualifier(tail);
            matches!(tail, ["working"])
        }
        ["does", rest @ ..] => {
            let rest = rest.strip_prefix(&["the"]).unwrap_or(rest);
            let Some(tail) = strip_registration_target(rest, false) else {
                return false;
            };
            let tail = strip_app_qualifier(tail);
            matches!(tail, ["work"])
        }
        _ => false,
    }
}

fn matches_noun_check_frame(words: &[&str]) -> bool {
    let words = words.strip_prefix(&["the"]).unwrap_or(words);
    let Some(tail) = strip_registration_target(words, false) else {
        return false;
    };
    let tail = strip_app_qualifier(tail);
    matches!(tail, ["check" | "test" | "verification"])
}

fn strip_registration_target<'a>(
    words: &'a [&'a str],
    allow_bare_register: bool,
) -> Option<&'a [&'a str]> {
    let (tail, bare_register_verb) = match words {
        ["new", "user", "registration", rest @ ..]
        | ["user", "registration", rest @ ..]
        | ["new", "account", "registration", rest @ ..]
        | ["account", "registration", rest @ ..]
        | ["registration", rest @ ..] => (rest, false),

        ["register", "a", "new", "user", rest @ ..]
        | ["register", "new", "user", rest @ ..]
        | ["register", "a", "user", rest @ ..]
        | ["register", "user", rest @ ..]
        | ["register", "a", "new", "account", rest @ ..]
        | ["register", "new", "account", rest @ ..]
        | ["register", "an", "account", rest @ ..]
        | ["register", "account", rest @ ..] => (rest, false),

        ["registering", "a", "new", "user", rest @ ..]
        | ["registering", "new", "user", rest @ ..]
        | ["registering", "a", "user", rest @ ..]
        | ["registering", "user", rest @ ..]
        | ["registering", "an", "account", rest @ ..]
        | ["registering", "account", rest @ ..] => (rest, false),

        ["new", "user", "sign", "up", rest @ ..]
        | ["user", "sign", "up", rest @ ..]
        | ["sign", "up", rest @ ..]
        | ["new", "user", "signup", rest @ ..]
        | ["user", "signup", rest @ ..]
        | ["signup", rest @ ..]
        | ["signing", "up", rest @ ..] => (rest, false),

        ["create", "a", "new", "account", rest @ ..]
        | ["create", "new", "account", rest @ ..]
        | ["create", "an", "account", rest @ ..]
        | ["create", "account", rest @ ..]
        | ["creating", "a", "new", "account", rest @ ..]
        | ["creating", "an", "account", rest @ ..]
        | ["creating", "account", rest @ ..]
        | ["new", "account", "creation", rest @ ..]
        | ["account", "creation", rest @ ..] => (rest, false),

        ["register", rest @ ..] => (rest, true),

        _ => return None,
    };

    let (tail, has_ui_noun) = strip_ui_noun(tail);
    if bare_register_verb && !allow_bare_register && !has_ui_noun {
        return None;
    }
    Some(tail)
}

fn strip_ui_noun<'a>(words: &'a [&'a str]) -> (&'a [&'a str], bool) {
    match words {
        [
            "page" | "form" | "flow" | "screen" | "button" | "feature" | "functionality"
            | "process",
            rest @ ..,
        ] => (rest, true),
        _ => (words, false),
    }
}

fn strip_app_qualifier<'a>(words: &'a [&'a str]) -> &'a [&'a str] {
    match words {
        [
            "in" | "on" | "for",
            "this" | "the" | "my",
            "app" | "application" | "site" | "website" | "project",
            rest @ ..,
        ] => rest,
        _ => words,
    }
}

fn matches_optional_qualifier_and_status(tail: &[&str]) -> bool {
    let after_qual = strip_app_qualifier(tail);
    if matches_status(after_qual) {
        return true;
    }
    let after_status = strip_status(tail);
    if let Some(rest) = after_status {
        return strip_app_qualifier(rest).is_empty();
    }
    false
}

fn matches_status(tail: &[&str]) -> bool {
    matches!(
        tail,
        [] | ["works"] | ["work"] | ["working"] | ["is", "working"]
    )
}

fn strip_status<'a>(tail: &'a [&'a str]) -> Option<&'a [&'a str]> {
    match tail {
        ["is", "working", rest @ ..] => Some(rest),
        ["works" | "work" | "working", rest @ ..] => Some(rest),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::requested;

    #[test]
    fn accepts_explicit_registration_verification_requests() {
        let cases = [
            "can you check the register new user is working or nto",
            "can you check the register new user is working or not",
            "check user registration",
            "check new user registration",
            "verify sign-up works",
            "test signup",
            "test sign up",
            "validate create account",
            "please check if we can register a new user",
            "could you verify whether a new user can register in this app",
            "can you please test that create an account works",
            "check the registration form in this project",
            "verify the sign-up flow works on this site",
            "test the register button",
            "check if user registration is working",
            "is new user registration working",
            "does sign up work",
            "new user registration test",
            "sign up check",
            "check account creation in my app",
        ];

        for case in cases {
            assert!(requested(case), "expected true for: {case:?}");
        }
    }

    #[test]
    fn rejects_negations_explanations_commands_extra_actions_and_other_targets() {
        let cases = [
            "",
            "   ",
            // Commands to actually create an account
            "register a new user",
            "sign up",
            "create an account",
            "please create a new account",
            "can you register a new user",
            "register new user alice",
            // Negations
            "don't check user registration",
            "do not verify sign up",
            "never test create account",
            "check registration is not working",
            "check user registration, not login",
            "skip registration check",
            // Explanations / open-ended questions
            "how does user registration work",
            "why is sign up failing",
            "explain how to register a new user",
            "what is account creation",
            "where is the sign up page",
            "show me how to sign up",
            // Extra actions / multi-step requests
            "check user registration and login",
            "test sign up and then open dashboard",
            "verify registration and take a screenshot",
            "check sign up with email test@example.com",
            "test create account and password reset",
            // Tests of other things
            "check login",
            "verify sign-in works",
            "test password reset",
            "check logout",
            "test user profile",
            "check register",
            "check register works",
            "verify the app works",
        ];

        for case in cases {
            assert!(!requested(case), "expected false for: {case:?}");
        }
    }

    #[test]
    fn rejects_oversized_input() {
        let long_goal = format!("check user registration {}", "a".repeat(600));
        assert!(!requested(&long_goal));
    }
}
