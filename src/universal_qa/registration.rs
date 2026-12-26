use super::*;

pub(crate) fn route(path: &str) -> bool {
    path.starts_with('/')
        && !path.contains("//")
        && path.len() <= 200
        && path
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_'))
        && matches!(
            path.trim_end_matches('/').rsplit('/').next(),
            Some("register" | "registration" | "signup" | "sign-up" | "create-account")
        )
}

pub(super) fn target(base: &str, analysis: &PreparedQa) -> String {
    if let Some(path) = &analysis.registration_route
        && base.split('/').skip(3).all(str::is_empty)
    {
        return format!("{}{path}", base.trim_end_matches('/'));
    }
    web_login::login_url(base, analysis.login_route.as_deref())
}

// Return fixed observations only. Never collect field values or click submit.
const INSPECT: &str = r#"((origin,follow)=>{
    if(location.origin+'/'!==origin) return 'outside';
    const visible=e=>e.getClientRects().length && !e.closest('[hidden],[inert]') &&
      getComputedStyle(e).visibility==='visible' && getComputedStyle(e).opacity!=='0';
    const label=e=>(e.innerText||e.getAttribute('aria-label')||(e.type==='submit'?e.value:'')||'').trim();
    const signup=/^(?:register(?: now| new user)?|sign\s*up|create (?:an? |my |new |[\p{L}]+ )?account)$/iu;
    const forms=[...document.forms].filter(f=>{
      const fields=[...f.elements].filter(visible);
      const submits=fields.filter(e=>e.type==='submit' && signup.test(label(e)));
      return submits.length===1 && fields.some(e=>e.type==='password' && !e.disabled && !e.readOnly) &&
        fields.some(e=>['email','text','tel'].includes(e.type) && !e.disabled && !e.readOnly) &&
        new URL(f.action).origin===location.origin && !submits[0].hasAttribute('formaction');
    });
    if(forms.length>1)return 'ambiguous';
    if(forms.length===1) {
        const fields=[...forms[0].elements].filter(e=>visible(e) && e instanceof HTMLInputElement && !['button','submit','hidden'].includes(e.type));
        return fields.length;
    }
    if(!follow)return 'waiting';
    const links=[...document.querySelectorAll('a[href],button,[role=tab]')].filter(e=>{
        if(!visible(e)||e.matches(':disabled,[aria-disabled=true],[aria-selected=true]')||!signup.test(label(e)))return false;
        if(e.tagName==='A')return e.origin===location.origin && !e.target && !e.download && !e.search && /\/(register|registration|sign-?up|create-account)\/?$/i.test(e.pathname);
        return !e.closest('form,a') && (e.type==='button'||e.role==='tab');
    });
    if(links.length!==1)return 'waiting';
    links[0].click();return 'opened';
})"#;

pub(super) fn inspect(driver: &mut UniversalDriver<'_>) -> Result<Value, String> {
    let until = Instant::now() + Duration::from_secs(8);
    let mut follow = true;
    let mut last = None;
    while Instant::now() < until {
        driver.progress.check()?;
        let probe = format!("{INSPECT}({},{follow})", json!(driver.origin));
        let result = driver.eval_raw(&probe, Duration::from_secs(2))?;
        if result == "outside" || result == "ambiguous" {
            break;
        }
        if result == "opened" {
            follow = false;
        }
        let count = result.as_u64();
        if let Some(n) = count
            && last == count
        {
            return Ok(case(
                "Inspect registration form",
                "inconclusive",
                &format!(
                    "Registration form opened with {n} visible inputs, an account field, password and submit control. Account creation remains unverified. No details were submitted."
                ),
            ));
        }
        last = count;
        thread::sleep(Duration::from_millis(150));
    }
    Err("The local page did not expose one identifiable registration form. No details were submitted.".into())
}

#[test]
fn registration_route_stays_local() {
    assert!(route("/auth/sign-up"));
    for path in [
        "//other/register",
        "/login",
        "/../register",
        "/signup?redirect=other",
    ] {
        assert!(!route(path));
    }
}
