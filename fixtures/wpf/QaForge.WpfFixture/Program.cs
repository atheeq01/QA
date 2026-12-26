using System;
using System.Collections.Generic;
using System.IO;
using System.Text;
using System.Text.Json;
using System.Windows;
using System.Windows.Automation;
using System.Windows.Controls;
using System.Windows.Input;
using System.Windows.Media;
using QaForge.DesktopStyleHelper;

namespace QaForge.WpfFixture;

internal static class Program
{
    [STAThread]
    private static int Main(string[] args)
    {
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

        var app = new Application();
        var win = new MainWpfWindow(stateFile, brokenMode);
        using var helper = StyleHelperBootstrap.TryStartWpf(win);
        app.Run(win);
        return 0;
    }
}

internal sealed class MainWpfWindow : Window
{
    private const string ExpectedSyntheticPass = "SYNTHETIC_VALID_PASS_2026";

    private readonly string? _stateFile;
    private readonly string? _brokenMode;

    private readonly StackPanel _loginView;
    private readonly TextBox _usernameInput;
    private readonly PasswordBox _passwordInput;
    private readonly ComboBox _departmentSelect;
    private readonly CheckBox _rememberCheck;
    private readonly Label _loginErrorLabel;

    private readonly StackPanel _dashboardView;
    private readonly Label _signedInBanner;
    private readonly TextBox _searchInput;
    private readonly Label _keydownCountLabel;
    private readonly Label _customerAlphaRow;
    private readonly Label _customerCafeRow;
    private readonly Label _searchEmptyLabel;
    private readonly Label _coveredStatusLabel;
    private readonly Label _overlayBlockerPanel;

    private int _searchKeydowns;

    public MainWpfWindow(string? stateFile, string? brokenMode)
    {
        _stateFile = stateFile;
        _brokenMode = brokenMode;

        Title = "QA Forge WPF Fixture";
        SetAuto(this, "MainWindow", "QA Forge WPF Fixture");
        WindowStartupLocation = WindowStartupLocation.Manual;
        Left = 90;
        Top = 90;
        Width = 760;
        Height = 640;
        Topmost = true;
        Background = new SolidColorBrush(Color.FromRgb(245, 247, 245));
        FontFamily = new FontFamily("Segoe UI");
        FontSize = 13;

        var rootGrid = new Grid { Margin = new Thickness(20) };

        // --- Login View ---
        _loginView = new StackPanel
        {
            Background = Brushes.White
        };
        SetAuto(_loginView, "LoginView", "Login fixture");

        var heading = new Label
        {
            Content = "QA Forge WPF Login",
            FontSize = 18,
            FontWeight = FontWeights.Bold,
            Foreground = new SolidColorBrush(Color.FromRgb(23, 46, 42))
        };
        SetAuto(heading, "LoginHeading", "QA Forge WPF Login");

        var lowContrast = new Label
        {
            Content = "Deliberately low contrast helper text",
            Foreground = new SolidColorBrush(Color.FromRgb(215, 217, 215)),
            Background = Brushes.White,
            Padding = new Thickness(4, 2, 4, 2)
        };
        SetAuto(lowContrast, "LowContrastLabel", "Deliberately low contrast helper text");

        _usernameInput = new TextBox { Width = 280, HorizontalAlignment = HorizontalAlignment.Left, Margin = new Thickness(12, 6, 0, 6) };
        SetAuto(_usernameInput, "UsernameInput", "Username");

        _passwordInput = new PasswordBox
        {
            Password = "SYNTHETIC_WIN_SECRET_VALUE",
            Width = 280,
            HorizontalAlignment = HorizontalAlignment.Left,
            Margin = new Thickness(12, 6, 0, 6)
        };
        SetAuto(_passwordInput, "PasswordInput", "Synthetic token");
        var entryReady = new Label
        {
            Content = "Waiting for input",
            Padding = new Thickness(0),
        };
        SetAuto(entryReady, "EntryReadyIndicator", "Waiting for input");
        _passwordInput.PasswordChanged += (_, _) =>
        {
            using var entry = _passwordInput.SecurePassword;
            var state = entry.Length == ExpectedSyntheticPass.Length
                ? "Input ready" : "Waiting for input";
            entryReady.Content = state;
            AutomationProperties.SetName(entryReady, state);
        };

        _departmentSelect = new ComboBox
        {
            Width = 280,
            HorizontalAlignment = HorizontalAlignment.Left,
            Margin = new Thickness(12, 6, 0, 6)
        };
        SetAuto(_departmentSelect, "DepartmentSelect", "Department");
        foreach (var dept in new[] { "qa", "ops", "finance" })
        {
            var item = new ComboBoxItem { Content = dept };
            SetAuto(item, $"DeptOption_{dept}", dept);
            _departmentSelect.Items.Add(item);
        }
        _departmentSelect.SelectedIndex = 0;

        _rememberCheck = new CheckBox
        {
            Content = "Remember session",
            Margin = new Thickness(12, 6, 0, 6)
        };
        SetAuto(_rememberCheck, "RememberMeCheck", "Remember session");

        _loginErrorLabel = new Label
        {
            Content = string.Empty,
            Foreground = new SolidColorBrush(Color.FromRgb(185, 28, 28)),
            Visibility = Visibility.Collapsed,
            Margin = new Thickness(12, 4, 0, 4)
        };
        SetAuto(_loginErrorLabel, "LoginErrorLabel", string.Empty);

        var loginBtnRow = new StackPanel { Orientation = Orientation.Horizontal, Margin = new Thickness(12, 8, 0, 12) };
        var signInBtn = new Button
        {
            Content = "Sign in",
            Width = 120,
            Height = 34,
            Background = new SolidColorBrush(Color.FromRgb(23, 107, 77)),
            Foreground = Brushes.White,
            Padding = new Thickness(10, 4, 10, 4),
            Margin = new Thickness(0, 0, 12, 0)
        };
        SetAuto(signInBtn, "SignInButton", "Sign in");
        signInBtn.Click += (_, _) => HandleSignIn();

        var openDashBtn = new Button
        {
            Content = "Open dashboard",
            Width = 140,
            Height = 34
        };
        SetAuto(openDashBtn, "OpenDashboardButton", "Open dashboard");
        openDashBtn.Click += (_, _) => ShowDashboard(null);

        loginBtnRow.Children.Add(signInBtn);
        loginBtnRow.Children.Add(openDashBtn);

        _loginView.Children.Add(heading);
        _loginView.Children.Add(lowContrast);
        _loginView.Children.Add(_usernameInput);
        _loginView.Children.Add(_passwordInput);
        _loginView.Children.Add(entryReady);
        _loginView.Children.Add(_departmentSelect);
        _loginView.Children.Add(_rememberCheck);
        _loginView.Children.Add(_loginErrorLabel);
        _loginView.Children.Add(loginBtnRow);

        // --- Dashboard View ---
        _dashboardView = new StackPanel
        {
            Background = Brushes.White,
            Visibility = Visibility.Collapsed
        };
        SetAuto(_dashboardView, "DashboardView", "Dashboard fixture");

        var dashHeading = new Label
        {
            Content = "Dashboard",
            FontSize = 18,
            FontWeight = FontWeights.Bold
        };
        SetAuto(dashHeading, "DashboardHeading", "Dashboard");

        _signedInBanner = new Label { Visibility = Visibility.Collapsed };
        SetAuto(_signedInBanner, "SignedInBanner", string.Empty);

        var searchRow = new StackPanel { Orientation = Orientation.Horizontal, Margin = new Thickness(12, 6, 0, 6) };
        _searchInput = new TextBox { Width = 240, Height = 28 };
        SetAuto(_searchInput, "SearchInput", "Search customers");
        _searchInput.PreviewTextInput += (_, ev) =>
        {
            if (!string.IsNullOrEmpty(ev.Text))
            {
                foreach (var ch in ev.Text)
                {
                    if (!char.IsControl(ch))
                    {
                        IncrementKeydowns();
                    }
                }
            }
        };
        _searchInput.PreviewKeyDown += (_, ev) =>
        {
            if (ev.Key == Key.Space)
            {
                IncrementKeydowns();
            }
            else if (ev.Key == Key.Enter || ev.Key == Key.Return)
            {
                IncrementKeydowns();
                ev.Handled = true;
                ExecuteSearch();
            }
        };

        var searchBtn = new Button { Content = "Search", Width = 90, Height = 28, Margin = new Thickness(8, 0, 8, 0) };
        SetAuto(searchBtn, "SearchSubmitButton", "Search");
        searchBtn.Click += (_, _) => ExecuteSearch();

        _keydownCountLabel = new Label { Content = "Keydowns: 0" };
        SetAuto(_keydownCountLabel, "KeydownCountLabel", "Keydowns: 0");

        searchRow.Children.Add(_searchInput);
        searchRow.Children.Add(searchBtn);
        searchRow.Children.Add(_keydownCountLabel);

        _customerAlphaRow = new Label { Content = "Customer Alpha (qa)", Visibility = Visibility.Collapsed };
        SetAuto(_customerAlphaRow, "CustomerAlphaRow", "Customer Alpha");

        _customerCafeRow = new Label { Content = "Café 日本語 (qa)", Visibility = Visibility.Collapsed };
        SetAuto(_customerCafeRow, "CustomerCafeRow", "Café 日本語");

        _searchEmptyLabel = new Label { Content = "No matching customers", Visibility = Visibility.Collapsed };
        SetAuto(_searchEmptyLabel, "SearchEmptyLabel", "No matching customers");

        var edgeRow = new StackPanel { Orientation = Orientation.Horizontal, Margin = new Thickness(12, 8, 0, 8) };
        var openFirst = new Button { Content = "Open", Width = 84, Height = 30, Margin = new Thickness(0, 0, 8, 0) };
        SetAuto(openFirst, "OpenFirstButton", "Open");
        var openSecond = new Button { Content = "Open", Width = 84, Height = 30, Margin = new Thickness(0, 0, 8, 0) };
        SetAuto(openSecond, "OpenSecondButton", "Open");
        var disabledBtn = new Button { Content = "Disabled action", Width = 128, Height = 30, IsEnabled = false };
        SetAuto(disabledBtn, "DisabledActionButton", "Disabled action");
        edgeRow.Children.Add(openFirst);
        edgeRow.Children.Add(openSecond);
        edgeRow.Children.Add(disabledBtn);

        var coverRow = new StackPanel { Orientation = Orientation.Horizontal, Margin = new Thickness(12, 8, 0, 8) };
        var coverCell = new Grid { Width = 148, Height = 40 };
        var coveredBtn = new Button { Content = "Covered action", Width = 140, Height = 34 };
        SetAuto(coveredBtn, "CoveredButton", "Covered action");
        _coveredStatusLabel = new Label { Content = "Covered invoked", Visibility = Visibility.Collapsed, Margin = new Thickness(8, 0, 0, 0) };
        SetAuto(_coveredStatusLabel, "CoveredStatusLabel", "Covered invoked");
        coveredBtn.Click += (_, _) => _coveredStatusLabel.Visibility = Visibility.Visible;

        _overlayBlockerPanel = new Label
        {
            Content = "Overlay blocker",
            Background = new SolidColorBrush(Color.FromRgb(160, 160, 160)),
            Width = 148,
            Height = 40,
            Visibility = Visibility.Collapsed
        };
        SetAuto(_overlayBlockerPanel, "OverlayBlockerPanel", "Overlay blocker");
        Panel.SetZIndex(_overlayBlockerPanel, 99);

        coverCell.Children.Add(coveredBtn);
        coverCell.Children.Add(_overlayBlockerPanel);

        var toggleOverlayBtn = new Button { Content = "Toggle overlay", Width = 136, Height = 34, Margin = new Thickness(12, 0, 0, 0) };
        SetAuto(toggleOverlayBtn, "ToggleOverlayButton", "Toggle overlay");
        toggleOverlayBtn.Click += (_, _) =>
        {
            _overlayBlockerPanel.Visibility = _overlayBlockerPanel.Visibility == Visibility.Visible
                ? Visibility.Collapsed
                : Visibility.Visible;
        };

        coverRow.Children.Add(coverCell);
        coverRow.Children.Add(toggleOverlayBtn);
        coverRow.Children.Add(_coveredStatusLabel);

        var backBtn = new Button
        {
            Content = "Back to login",
            Width = 130,
            Height = 32,
            HorizontalAlignment = HorizontalAlignment.Left,
            Margin = new Thickness(12, 10, 0, 12)
        };
        SetAuto(backBtn, "BackToLoginButton", "Back to login");
        backBtn.Click += (_, _) =>
        {
            _dashboardView.Visibility = Visibility.Collapsed;
            _loginView.Visibility = Visibility.Visible;
            PersistOracleState(false, null, null, false);
        };

        _dashboardView.Children.Add(dashHeading);
        _dashboardView.Children.Add(_signedInBanner);
        _dashboardView.Children.Add(searchRow);
        _dashboardView.Children.Add(_customerAlphaRow);
        _dashboardView.Children.Add(_customerCafeRow);
        _dashboardView.Children.Add(_searchEmptyLabel);
        _dashboardView.Children.Add(edgeRow);
        _dashboardView.Children.Add(coverRow);
        _dashboardView.Children.Add(backBtn);

        rootGrid.Children.Add(_loginView);
        rootGrid.Children.Add(_dashboardView);
        Content = rootGrid;

        PersistOracleState(false, null, null, false);
    }

    private static void SetAuto(DependencyObject el, string id, string name)
    {
        AutomationProperties.SetAutomationId(el, id);
        AutomationProperties.SetName(el, name);
    }

    private void IncrementKeydowns()
    {
        _searchKeydowns++;
        var text = $"Keydowns: {_searchKeydowns}";
        _keydownCountLabel.Content = text;
        AutomationProperties.SetName(_keydownCountLabel, text);
    }

    private void HandleSignIn()
    {
        var user = _usernameInput.Text.Trim();
        if (string.IsNullOrEmpty(user))
        {
            _loginErrorLabel.Content = "Username is required";
            AutomationProperties.SetName(_loginErrorLabel, "Username is required");
            _loginErrorLabel.Visibility = Visibility.Visible;
            return;
        }

        if (!string.Equals(_passwordInput.Password, ExpectedSyntheticPass, StringComparison.Ordinal))
        {
            _loginErrorLabel.Content = "Sign-in rejected";
            AutomationProperties.SetName(_loginErrorLabel, "Sign-in rejected");
            _loginErrorLabel.Visibility = Visibility.Visible;
            PersistOracleState(false, null, null, false);
            return;
        }

        _loginErrorLabel.Visibility = Visibility.Collapsed;
        var dept = (_departmentSelect.SelectedItem as ComboBoxItem)?.Content?.ToString() ?? "qa";
        var persistedUser = string.Equals(_brokenMode, "wrong_identity", StringComparison.Ordinal)
            ? "impostor-wrong-user"
            : user;
        PersistOracleState(true, persistedUser, dept, _rememberCheck.IsChecked == true);
        ShowDashboard(user);
    }

    private void ShowDashboard(string? signedInUser)
    {
        if (!string.IsNullOrEmpty(signedInUser))
        {
            var msg = $"Signed in as {signedInUser}";
            _signedInBanner.Content = msg;
            AutomationProperties.SetName(_signedInBanner, msg);
            _signedInBanner.Visibility = Visibility.Visible;
        }
        else
        {
            _signedInBanner.Visibility = Visibility.Collapsed;
        }
        _loginView.Visibility = Visibility.Collapsed;
        _dashboardView.Visibility = Visibility.Visible;
    }

    private void ExecuteSearch()
    {
        _customerAlphaRow.Visibility = Visibility.Collapsed;
        _customerCafeRow.Visibility = Visibility.Collapsed;
        _searchEmptyLabel.Visibility = Visibility.Collapsed;

        if (string.Equals(_brokenMode, "broken_search", StringComparison.Ordinal))
        {
            _searchEmptyLabel.Visibility = Visibility.Visible;
            return;
        }

        var q = _searchInput.Text.Trim();
        var matched = false;
        if ("Customer Alpha".Contains(q, StringComparison.OrdinalIgnoreCase))
        {
            _customerAlphaRow.Visibility = Visibility.Visible;
            matched = true;
        }
        if ("Café 日本語".Contains(q, StringComparison.OrdinalIgnoreCase))
        {
            _customerCafeRow.Visibility = Visibility.Visible;
            matched = true;
        }
        if (!matched)
        {
            _searchEmptyLabel.Visibility = Visibility.Visible;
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
