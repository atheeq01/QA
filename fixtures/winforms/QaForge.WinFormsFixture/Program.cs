using System;
using System.Collections.Generic;
using System.Drawing;
using System.IO;
using System.Text;
using System.Text.Json;
using System.Windows.Forms;
using QaForge.DesktopStyleHelper;

namespace QaForge.WinFormsFixture;

internal static class Program
{
    [STAThread]
    private static int Main(string[] args)
    {
        Application.SetHighDpiMode(HighDpiMode.PerMonitorV2);
        Application.EnableVisualStyles();
        Application.SetCompatibleTextRenderingDefault(false);

        string? stateFile = null;
        string? brokenMode = null;
        for (var i = 0; i < args.Length; i++)
        {
            if (args[i] == "--state-file" && i + 1 < args.Length)
            {
                stateFile = args[++i];
            }
            else if (args[i] == "--broken-mode" && i + 1 < args.Length)
            {
                brokenMode = args[++i];
            }
        }

        using var form = new MainFixtureForm(stateFile, brokenMode);
        using var helper = StyleHelperBootstrap.TryStartWinForms(form);
        Application.Run(form);
        return 0;
    }
}

internal sealed class MainFixtureForm : Form
{
    private const string ExpectedSyntheticPass = "SYNTHETIC_VALID_PASS_2026";

    private readonly string? _stateFile;
    private readonly string? _brokenMode;

    private readonly Panel _loginView;
    private readonly TextBox _usernameInput;
    private readonly TextBox _passwordInput;
    private readonly ComboBox _departmentSelect;
    private readonly CheckBox _rememberCheck;
    private readonly Label _loginErrorLabel;

    private readonly Panel _dashboardView;
    private readonly Label _signedInBanner;
    private readonly TextBox _searchInput;
    private readonly Label _keydownCountLabel;
    private readonly Label _customerAlphaRow;
    private readonly Label _customerCafeRow;
    private readonly Label _searchEmptyLabel;
    private readonly Label _coveredStatusLabel;
    private readonly Panel _overlayBlockerPanel;

    private int _searchKeydowns;

    public MainFixtureForm(string? stateFile, string? brokenMode)
    {
        _stateFile = stateFile;
        _brokenMode = brokenMode;

        Name = "MainWindow";
        Text = "QA Forge WinForms Fixture";
        AccessibleName = "QA Forge WinForms Fixture";
        StartPosition = FormStartPosition.Manual;
        Location = new Point(80, 80);
        Size = new Size(760, 620);
        BackColor = Color.FromArgb(245, 247, 245);
        Font = new Font("Segoe UI", 9.75f, FontStyle.Regular);
        TopMost = true;

        // --- Login View ---
        _loginView = new Panel
        {
            Name = "LoginView",
            AccessibleName = "Login fixture",
            Location = new Point(20, 20),
            Size = new Size(700, 540),
            BackColor = Color.White
        };

        var title = new Label
        {
            Name = "LoginHeading",
            Text = "QA Forge WinForms Login",
            AccessibleName = "QA Forge WinForms Login",
            Font = new Font("Segoe UI", 14f, FontStyle.Bold),
            ForeColor = Color.FromArgb(23, 46, 42),
            Location = new Point(24, 20),
            Size = new Size(400, 32)
        };

        var lowContrast = new Label
        {
            Name = "LowContrastLabel",
            Text = "Deliberately low contrast helper text",
            AccessibleName = "Deliberately low contrast helper text",
            ForeColor = Color.FromArgb(215, 217, 215),
            BackColor = Color.White,
            Location = new Point(24, 56),
            Size = new Size(420, 24)
        };

        var userLbl = new Label
        {
            Name = "UsernameLabel",
            Text = "Username",
            AccessibleName = "Username label",
            Location = new Point(24, 92),
            Size = new Size(120, 20)
        };
        _usernameInput = new TextBox
        {
            Name = "UsernameInput",
            AccessibleName = "Username",
            Location = new Point(24, 114),
            Size = new Size(280, 28)
        };

        var passLbl = new Label
        {
            Name = "PasswordLabel",
            Text = "Synthetic key",
            AccessibleName = "Synthetic key",
            Location = new Point(24, 152),
            Size = new Size(120, 20)
        };
        _passwordInput = new TextBox
        {
            Name = "PasswordInput",
            AccessibleName = "Synthetic token",
            UseSystemPasswordChar = true,
            Text = "SYNTHETIC_WIN_SECRET_VALUE",
            Location = new Point(24, 174),
            Size = new Size(280, 28)
        };

        var deptLbl = new Label
        {
            Name = "DepartmentLabel",
            Text = "Department",
            AccessibleName = "Department label",
            Location = new Point(24, 212),
            Size = new Size(120, 20)
        };
        _departmentSelect = new ComboBox
        {
            Name = "DepartmentSelect",
            AccessibleName = "Department",
            DropDownStyle = ComboBoxStyle.DropDownList,
            Location = new Point(24, 234),
            Size = new Size(280, 28)
        };
        _departmentSelect.Items.AddRange(new object[] { "qa", "ops", "finance" });
        _departmentSelect.SelectedIndex = 0;

        _rememberCheck = new CheckBox
        {
            Name = "RememberMeCheck",
            Text = "Remember session",
            AccessibleName = "Remember session",
            Location = new Point(24, 274),
            Size = new Size(220, 26)
        };

        _loginErrorLabel = new Label
        {
            Name = "LoginErrorLabel",
            Text = string.Empty,
            AccessibleName = string.Empty,
            ForeColor = Color.FromArgb(185, 28, 28),
            Location = new Point(24, 308),
            Size = new Size(420, 24),
            Visible = false
        };

        var signInBtn = new Button
        {
            Name = "SignInButton",
            Text = "Sign in",
            AccessibleName = "Sign in",
            BackColor = Color.FromArgb(23, 107, 77),
            ForeColor = Color.White,
            FlatStyle = FlatStyle.Flat,
            Padding = new Padding(10, 4, 10, 4),
            Location = new Point(24, 342),
            Size = new Size(130, 36)
        };
        signInBtn.Click += (_, _) => HandleSignIn();

        var openDashBtn = new Button
        {
            Name = "OpenDashboardButton",
            Text = "Open dashboard",
            AccessibleName = "Open dashboard",
            Location = new Point(168, 342),
            Size = new Size(150, 36)
        };
        openDashBtn.Click += (_, _) => ShowDashboard(null);

        _loginView.Controls.AddRange(new Control[]
        {
            title, lowContrast, userLbl, _usernameInput, passLbl, _passwordInput,
            deptLbl, _departmentSelect, _rememberCheck, _loginErrorLabel, signInBtn, openDashBtn
        });

        // --- Dashboard View ---
        _dashboardView = new Panel
        {
            Name = "DashboardView",
            AccessibleName = "Dashboard fixture",
            Location = new Point(20, 20),
            Size = new Size(700, 540),
            BackColor = Color.White,
            Visible = false
        };

        var dashHeading = new Label
        {
            Name = "DashboardHeading",
            Text = "Dashboard",
            AccessibleName = "Dashboard",
            Font = new Font("Segoe UI", 14f, FontStyle.Bold),
            Location = new Point(24, 18),
            Size = new Size(260, 30)
        };

        _signedInBanner = new Label
        {
            Name = "SignedInBanner",
            Text = string.Empty,
            AccessibleName = string.Empty,
            Location = new Point(24, 52),
            Size = new Size(420, 24),
            Visible = false
        };

        _searchInput = new TextBox
        {
            Name = "SearchInput",
            AccessibleName = "Search customers",
            Location = new Point(24, 88),
            Size = new Size(260, 28)
        };
        _searchInput.KeyPress += (_, ev) =>
        {
            if (!char.IsControl(ev.KeyChar))
            {
                IncrementKeydowns();
            }
        };
        _searchInput.KeyDown += (_, ev) =>
        {
            if (ev.KeyCode == Keys.Enter)
            {
                IncrementKeydowns();
                ev.SuppressKeyPress = true;
                ev.Handled = true;
                ExecuteSearch();
            }
        };

        var searchBtn = new Button
        {
            Name = "SearchSubmitButton",
            Text = "Search",
            AccessibleName = "Search",
            Location = new Point(296, 86),
            Size = new Size(96, 30)
        };
        searchBtn.Click += (_, _) => ExecuteSearch();

        _keydownCountLabel = new Label
        {
            Name = "KeydownCountLabel",
            Text = "Keydowns: 0",
            AccessibleName = "Keydowns: 0",
            Location = new Point(406, 92),
            Size = new Size(160, 24)
        };

        _customerAlphaRow = new Label
        {
            Name = "CustomerAlphaRow",
            Text = "Customer Alpha (qa)",
            AccessibleName = "Customer Alpha",
            Location = new Point(24, 132),
            Size = new Size(340, 24),
            Visible = false
        };
        _customerCafeRow = new Label
        {
            Name = "CustomerCafeRow",
            Text = "Café 日本語 (qa)",
            AccessibleName = "Café 日本語",
            Location = new Point(24, 160),
            Size = new Size(340, 24),
            Visible = false
        };
        _searchEmptyLabel = new Label
        {
            Name = "SearchEmptyLabel",
            Text = "No matching customers",
            AccessibleName = "No matching customers",
            Location = new Point(24, 132),
            Size = new Size(340, 24),
            Visible = false
        };

        var openFirst = new Button
        {
            Name = "OpenFirstButton",
            Text = "Open",
            AccessibleName = "Open",
            Location = new Point(24, 210),
            Size = new Size(90, 32)
        };
        var openSecond = new Button
        {
            Name = "OpenSecondButton",
            Text = "Open",
            AccessibleName = "Open",
            Location = new Point(124, 210),
            Size = new Size(90, 32)
        };
        var disabledBtn = new Button
        {
            Name = "DisabledActionButton",
            Text = "Disabled action",
            AccessibleName = "Disabled action",
            Enabled = false,
            Location = new Point(224, 210),
            Size = new Size(130, 32)
        };

        var coveredBtn = new Button
        {
            Name = "CoveredButton",
            Text = "Covered action",
            AccessibleName = "Covered action",
            Location = new Point(24, 268),
            Size = new Size(140, 36)
        };
        _coveredStatusLabel = new Label
        {
            Name = "CoveredStatusLabel",
            Text = "Covered invoked",
            AccessibleName = "Covered invoked",
            Location = new Point(340, 274),
            Size = new Size(200, 24),
            Visible = false
        };
        coveredBtn.Click += (_, _) => _coveredStatusLabel.Visible = true;

        _overlayBlockerPanel = new Panel
        {
            Name = "OverlayBlockerPanel",
            AccessibleName = "Overlay blocker",
            BackColor = Color.FromArgb(160, 160, 160),
            Location = new Point(20, 262),
            Size = new Size(150, 48),
            Visible = false
        };

        var toggleOverlayBtn = new Button
        {
            Name = "ToggleOverlayButton",
            Text = "Toggle overlay",
            AccessibleName = "Toggle overlay",
            Location = new Point(184, 268),
            Size = new Size(140, 36)
        };
        toggleOverlayBtn.Click += (_, _) =>
        {
            _overlayBlockerPanel.Visible = !_overlayBlockerPanel.Visible;
            if (_overlayBlockerPanel.Visible)
            {
                _overlayBlockerPanel.BringToFront();
            }
        };

        var backBtn = new Button
        {
            Name = "BackToLoginButton",
            Text = "Back to login",
            AccessibleName = "Back to login",
            Location = new Point(24, 340),
            Size = new Size(130, 34)
        };
        backBtn.Click += (_, _) =>
        {
            _dashboardView.Visible = false;
            _loginView.Visible = true;
            PersistOracleState(false, null, null, false);
        };

        _dashboardView.Controls.AddRange(new Control[]
        {
            dashHeading, _signedInBanner, _searchInput, searchBtn, _keydownCountLabel,
            _customerAlphaRow, _customerCafeRow, _searchEmptyLabel,
            openFirst, openSecond, disabledBtn, _overlayBlockerPanel, coveredBtn,
            toggleOverlayBtn, _coveredStatusLabel, backBtn
        });

        Controls.Add(_loginView);
        Controls.Add(_dashboardView);

        PersistOracleState(false, null, null, false);
    }

    private void IncrementKeydowns()
    {
        _searchKeydowns++;
        var text = $"Keydowns: {_searchKeydowns}";
        _keydownCountLabel.Text = text;
        _keydownCountLabel.AccessibleName = text;
    }

    private void HandleSignIn()
    {
        var user = _usernameInput.Text.Trim();
        if (string.IsNullOrEmpty(user))
        {
            _loginErrorLabel.Text = "Username is required";
            _loginErrorLabel.AccessibleName = "Username is required";
            _loginErrorLabel.Visible = true;
            return;
        }

        if (!string.Equals(_passwordInput.Text, ExpectedSyntheticPass, StringComparison.Ordinal))
        {
            _loginErrorLabel.Text = "Sign-in rejected";
            _loginErrorLabel.AccessibleName = "Sign-in rejected";
            _loginErrorLabel.Visible = true;
            PersistOracleState(false, null, null, false);
            return;
        }

        _loginErrorLabel.Visible = false;
        var dept = _departmentSelect.SelectedItem?.ToString() ?? "qa";
        var persistedUser = string.Equals(_brokenMode, "wrong_identity", StringComparison.Ordinal)
            ? "impostor-wrong-user"
            : user;
        PersistOracleState(true, persistedUser, dept, _rememberCheck.Checked);
        ShowDashboard(user);
    }

    private void ShowDashboard(string? signedInUser)
    {
        if (!string.IsNullOrEmpty(signedInUser))
        {
            var msg = $"Signed in as {signedInUser}";
            _signedInBanner.Text = msg;
            _signedInBanner.AccessibleName = msg;
            _signedInBanner.Visible = true;
        }
        else
        {
            _signedInBanner.Visible = false;
        }
        _loginView.Visible = false;
        _dashboardView.Visible = true;
    }

    private void ExecuteSearch()
    {
        _customerAlphaRow.Visible = false;
        _customerCafeRow.Visible = false;
        _searchEmptyLabel.Visible = false;

        if (string.Equals(_brokenMode, "broken_search", StringComparison.Ordinal))
        {
            _searchEmptyLabel.Visible = true;
            return;
        }

        var q = _searchInput.Text.Trim();
        var matched = false;
        if ("Customer Alpha".Contains(q, StringComparison.OrdinalIgnoreCase))
        {
            _customerAlphaRow.Visible = true;
            matched = true;
        }
        if ("Café 日本語".Contains(q, StringComparison.OrdinalIgnoreCase))
        {
            _customerCafeRow.Visible = true;
            matched = true;
        }
        if (!matched)
        {
            _searchEmptyLabel.Visible = true;
        }
    }

    private void PersistOracleState(bool authenticated, string? user, string? dept, bool rememberMe)
    {
        if (string.IsNullOrWhiteSpace(_stateFile))
        {
            return;
        }
        try
        {
            var payload = JsonSerializer.Serialize(new Dictionary<string, object?>
            {
                ["schema_version"] = 1,
                ["authenticated"] = authenticated,
                ["authenticated_user"] = user,
                ["department"] = dept,
                ["remember_me"] = rememberMe,
                ["broken_mode"] = _brokenMode
            });
            var tmp = _stateFile + ".tmp";
            File.WriteAllText(tmp, payload, new UTF8Encoding(false));
            File.Move(tmp, _stateFile, overwrite: true);
        }
        catch
        {
            // Ignore transient test-file errors.
        }
    }
}
