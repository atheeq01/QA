//! One first-run account on the operator-approved disposable desktop target.
use super::*;

const SIGN_OUT: &str = r#"(origin) => {
    if (location.origin + '/' !== origin || typeof window.__TAURI_INTERNALS__?.invoke !== 'function')
        return null;
    const visible = e => e.getClientRects().length && getComputedStyle(e).visibility === 'visible'
        && !e.closest('[hidden],[inert],[aria-disabled=true]') && !e.matches(':disabled');
    if ([...document.querySelectorAll('input[type=password]')].some(visible)) return null;
    const matches = [...document.querySelectorAll('button,a,[role=button],[role=menuitem]')]
        .filter(e=>visible(e) && /^(log\s*out|sign\s*out)$/i.test((e.innerText||e.getAttribute('aria-label')||e.title||'').trim()));
    if(matches.length!==1) return null;
    const el=matches[0];
    if(el.form || (el.href && new URL(el.href).origin!==location.origin)) return null;
    el.scrollIntoView({block:'center',behavior:'instant'});
    const r=el.getBoundingClientRect(), x=r.x+r.width/2, y=r.y+r.height/2;
    return el.contains(document.elementFromPoint(x,y)) ? [x,y] : null;
}"#;

pub(super) enum Outcome {
    SignedIn((String, String)),
    SignIn((String, String)),
    Manual(&'static str),
}

fn fresh_pair() -> Result<(String, String), String> {
    let mut bytes = [0u8; 24];
    getrandom::fill(&mut bytes).map_err(|_| "Unable to generate a disposable test account.")?;
    let user = format!(
        "QA{:016x}",
        u64::from_le_bytes(bytes[..8].try_into().unwrap())
    );
    let password = format!(
        "Aa9!{:032x}",
        u128::from_le_bytes(bytes[8..].try_into().unwrap())
    );
    Ok((user, password))
}

fn submit(driver: &mut UniversalDriver<'_>) -> Result<(String, String), String> {
    driver
        .progress
        .phase("Verifying the app connection and empty test account table")?;
    let db = driver.localdb.ok_or("No disposable database.")?;
    db.check_accounts(None)?;
    let pair = fresh_pair()?;
    driver
        .progress
        .phase("Creating a disposable administrator through the first-run form")?;
    submit_credentials(driver, &pair.0, &pair.1, true)?;
    Ok(pair)
}

fn confirm(
    driver: &mut UniversalDriver<'_>,
    pair: (String, String),
    login_check: bool,
) -> Result<Outcome, String> {
    let until = Instant::now() + Duration::from_secs(12);
    let mut verified = false;
    let mut prior = Value::Null;
    let mut clicked = false;
    let logout = format!("({SIGN_OUT})({})", json!(driver.origin));
    while Instant::now() < until {
        driver.progress.check()?;
        let state = login_state(driver)?;
        if !verified && matches!(state.as_str(), "missing" | "ready") {
            verified = driver
                .localdb
                .is_some_and(|db| db.check_accounts(Some(&pair.0)).is_ok());
            if verified {
                driver
                    .progress
                    .phase("Verified the new active account in this run's LocalDB")?;
            }
        }
        if verified && state == "ready" {
            return Ok(Outcome::SignIn(pair));
        }
        if verified && !clicked && state == "missing" {
            let point = driver.eval_raw(&logout, Duration::from_secs(2))?;
            if point == prior
                && let (Some(x), Some(y)) = (point[0].as_f64(), point[1].as_f64())
            {
                if !login_check {
                    return Ok(Outcome::SignedIn(pair));
                }
                driver
                    .progress
                    .phase("Signing out to test the actual sign-in button")?;
                driver.click_point(x, y)?;
                clicked = true;
            }
            prior = point;
        }
        thread::sleep(Duration::from_millis(200));
    }
    if verified && login_check {
        driver.progress.account_setup(Some(
            "The account was created. Sign out in the app so I can verify the login button.",
        ));
        return Ok(Outcome::SignIn(pair));
    }
    Ok(Outcome::Manual(
        "Setup was submitted once, but the account or session could not be confirmed. Check the test app before continuing.",
    ))
}

pub(super) fn attempt(
    driver: &mut UniversalDriver<'_>,
    login_check: bool,
) -> Result<Outcome, String> {
    let pair = match submit(driver) {
        Ok(pair) => pair,
        Err(_) => {
            driver.progress.check()?;
            return Ok(Outcome::Manual(
                "I could not verify the empty test database and first-run form or complete setup safely. Check the test app and finish setup manually.",
            ));
        }
    };
    confirm(driver, pair, login_check)
}

#[cfg(test)]
pub(super) fn exercise(driver: &mut UniversalDriver<'_>, host: &DesktopHost) -> Result<(), String> {
    // Keep one tagged .NET client alive like an app connection pool. It only
    // writes the synthetic username observed after the fixture form submits.
    let root = &host.scratch.0;
    let shell = PathBuf::from(std::env::var_os("SystemRoot").unwrap())
        .join("System32/WindowsPowerShell/v1.0/powershell.exe");
    let mut cmd = Command::new(shell);
    runtime::apply_sanitized_env(&mut cmd);
    runtime::configure_detached_stdio_and_flags(&mut cmd);
    configure_target(&mut cmd, root, &host.database);
    let mut client=cmd.current_dir(root).args(["-NoProfile","-NonInteractive","-Command",r#"
        $ErrorActionPreference='Stop'
        $db=New-Object System.Data.SqlClient.SqlConnection($env:ConnectionStrings__DefaultConnection)
        $db.Open()
        try {
            $q=$db.CreateCommand()
            $q.CommandText='CREATE TABLE dbo.Users (Username nvarchar(128), Role nvarchar(20), PasswordHash nvarchar(128), IsActive bit)'
            [void]$q.ExecuteNonQuery()
            $end=[DateTime]::UtcNow.AddSeconds(20)
            while ([DateTime]::UtcNow -lt $end) {
                if (Test-Path -LiteralPath 'done') {break}
                if (Test-Path -LiteralPath 'submitted') {
                    $user=Get-Content -LiteralPath 'submitted' -Raw
                    if ($user -match '^QA[0-9a-f]{16}$') {
                        $q.CommandText="INSERT dbo.Users VALUES (@name,'Admin','synthetic',1)"
                        [void]$q.Parameters.AddWithValue('@name',$user)
                        [void]$q.ExecuteNonQuery()
                        while (!(Test-Path -LiteralPath 'done') -and [DateTime]::UtcNow -lt $end) {Start-Sleep -Milliseconds 100}
                        break
                    }
                }
                Start-Sleep -Milliseconds 100
            }
        } finally {$db.Dispose()}
    "#]).spawn().map_err(|e|e.to_string())?;
    let result = (|| -> Result<(), String> {
        let until = Instant::now() + Duration::from_secs(6);
        while host.database.check_accounts(None).is_err() {
            if Instant::now() > until {
                return Err("Test connection was not identified".into());
            }
            thread::sleep(Duration::from_millis(120));
        }
        driver.eval_raw(include_str!("setup_fixture.js"), Duration::from_secs(2))?;
        driver.eval_raw(
            "window.onSyntheticSetup=name=>window.submittedUser=name;true",
            Duration::from_secs(1),
        )?;
        let pair = submit(driver)?;
        let name = driver.eval_raw("window.submittedUser", Duration::from_secs(1))?;
        assert_eq!(name, pair.0);
        fs::write(root.join("submitted"), name.as_str().unwrap()).map_err(|e| e.to_string())?;
        let check = login_button_only("check the login button and can see the dashboard or not");
        let Outcome::SignIn(pair) = confirm(driver, pair, check)? else {
            return Err("Setup did not return to login.".into());
        };
        assert_eq!(login_state(driver)?, "ready");
        assert!(!dashboard_visible(driver)?);
        sign_in(driver, &pair.0, &pair.1)?;
        assert!(wait_for_session(driver, true)?);
        assert_eq!(driver.eval_raw("window.setupCount===1 && window.loginCount===1 && !!document.querySelector('button') && document.body.innerText.includes('Dashboard')",Duration::from_secs(2))?,true);
        let Outcome::SignedIn(active) = confirm(driver, pair.clone(), false)? else {
            return Err("Missing active session".into());
        };
        driver.run_account = Some(active);
        assert!(!driver.restore_session()?);
        driver.eval_raw(
            "document.querySelector('button').click(); true",
            Duration::from_secs(2),
        )?;
        assert!(driver.restore_session()?);
        assert!(dashboard_visible(driver)?);
        assert_eq!(
            driver.eval_raw(
                "window.loginCount===2 && window.logoutCount===2 && !window.rejectedCount",
                Duration::from_secs(2)
            )?,
            true
        );
        assert!(host.database.check_accounts(None).is_err());
        assert!(
            !serde_json::to_string(&driver.progress.snapshot())
                .unwrap()
                .contains(&pair.1)
        );
        Ok(())
    })();
    let _ = fs::write(root.join("done"), "");
    if !client.wait().map_err(|e| e.to_string())?.success() {
        return Err("Fixture backend failed".into());
    }
    result
}
