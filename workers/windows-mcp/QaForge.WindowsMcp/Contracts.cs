using System.Collections.Generic;
using System.Text.Json.Serialization;

namespace QaForge.WindowsMcp;

[JsonUnmappedMemberHandling(JsonUnmappedMemberHandling.Disallow)]
public sealed class WinRectBounds
{
    [JsonPropertyName("unit")]
    public string Unit { get; set; } = string.Empty;

    [JsonPropertyName("x")]
    public double X { get; set; }

    [JsonPropertyName("y")]
    public double Y { get; set; }

    [JsonPropertyName("width")]
    public double Width { get; set; }

    [JsonPropertyName("height")]
    public double Height { get; set; }
}

[JsonUnmappedMemberHandling(JsonUnmappedMemberHandling.Disallow)]
public sealed class WinStyleField
{
    [JsonPropertyName("value")]
    public string Value { get; set; } = string.Empty;

    [JsonPropertyName("unit")]
    public string Unit { get; set; } = string.Empty;

    [JsonPropertyName("provenance")]
    public string Provenance { get; set; } = string.Empty;
}

[JsonUnmappedMemberHandling(JsonUnmappedMemberHandling.Disallow)]
public sealed class WinElementStyle
{
    [JsonPropertyName("foreground")]
    public WinStyleField? Foreground { get; set; }

    [JsonPropertyName("background")]
    public WinStyleField? Background { get; set; }

    [JsonPropertyName("font_family")]
    public WinStyleField FontFamily { get; set; } = new WinStyleField();

    [JsonPropertyName("font_size")]
    public WinStyleField FontSize { get; set; } = new WinStyleField();

    [JsonPropertyName("font_weight")]
    public WinStyleField FontWeight { get; set; } = new WinStyleField();

    [JsonPropertyName("padding")]
    public WinStyleField Padding { get; set; } = new WinStyleField();
}

[JsonUnmappedMemberHandling(JsonUnmappedMemberHandling.Disallow)]
public sealed class StyleHelperControlEntry
{
    [JsonPropertyName("automation_id")]
    public string AutomationId { get; set; } = string.Empty;

    [JsonPropertyName("foreground")]
    public WinStyleField? Foreground { get; set; }

    [JsonPropertyName("background")]
    public WinStyleField? Background { get; set; }

    [JsonPropertyName("font_family")]
    public WinStyleField FontFamily { get; set; } = new WinStyleField();

    [JsonPropertyName("font_size")]
    public WinStyleField FontSize { get; set; } = new WinStyleField();

    [JsonPropertyName("font_weight")]
    public WinStyleField FontWeight { get; set; } = new WinStyleField();

    [JsonPropertyName("padding")]
    public WinStyleField Padding { get; set; } = new WinStyleField();
}

[JsonUnmappedMemberHandling(JsonUnmappedMemberHandling.Disallow)]
public sealed class StyleHelperSnapshot
{
    [JsonPropertyName("schema_version")]
    public uint SchemaVersion { get; set; } = 1;

    [JsonPropertyName("pid")]
    public uint Pid { get; set; }

    [JsonPropertyName("toolkit")]
    public string Toolkit { get; set; } = string.Empty;

    [JsonPropertyName("controls")]
    public List<StyleHelperControlEntry> Controls { get; set; } = new List<StyleHelperControlEntry>();
}

[JsonUnmappedMemberHandling(JsonUnmappedMemberHandling.Disallow)]
public sealed class WinObservedElement
{
    [JsonPropertyName("automation_id")]
    public string? AutomationId { get; set; }

    [JsonPropertyName("role")]
    public string Role { get; set; } = string.Empty;

    [JsonPropertyName("name")]
    public string? Name { get; set; }

    [JsonPropertyName("class_name")]
    public string ClassName { get; set; } = string.Empty;

    [JsonPropertyName("enabled")]
    public bool Enabled { get; set; }

    [JsonPropertyName("visible")]
    public bool Visible { get; set; }

    [JsonPropertyName("offscreen")]
    public bool Offscreen { get; set; }

    [JsonPropertyName("redacted")]
    public bool Redacted { get; set; }

    [JsonPropertyName("patterns")]
    public List<string> Patterns { get; set; } = new List<string>();

    [JsonPropertyName("bounds_physical_px")]
    public WinRectBounds BoundsPhysicalPx { get; set; } = new WinRectBounds();

    [JsonPropertyName("bounds_window_px")]
    public WinRectBounds BoundsWindowPx { get; set; } = new WinRectBounds();

    [JsonPropertyName("bounds_dip")]
    public WinRectBounds BoundsDip { get; set; } = new WinRectBounds();

    [JsonPropertyName("style")]
    public WinElementStyle? Style { get; set; }
}

[JsonUnmappedMemberHandling(JsonUnmappedMemberHandling.Disallow)]
public sealed class UiObserveReport
{
    [JsonPropertyName("schema_version")]
    public uint SchemaVersion { get; set; } = 1;

    [JsonPropertyName("session_id")]
    public string SessionId { get; set; } = string.Empty;

    [JsonPropertyName("target_kind")]
    public string TargetKind { get; set; } = string.Empty;

    [JsonPropertyName("pid")]
    public uint Pid { get; set; }

    [JsonPropertyName("process_start_time_100ns")]
    public ulong ProcessStartTime100ns { get; set; }

    [JsonPropertyName("hwnd")]
    public long Hwnd { get; set; }

    [JsonPropertyName("observation_revision")]
    public ulong ObservationRevision { get; set; }

    [JsonPropertyName("window_title")]
    public string WindowTitle { get; set; } = string.Empty;

    [JsonPropertyName("dpi")]
    public uint Dpi { get; set; }

    [JsonPropertyName("scale_factor")]
    public double ScaleFactor { get; set; }

    [JsonPropertyName("style_mode")]
    public string StyleMode { get; set; } = string.Empty;

    [JsonPropertyName("truncated")]
    public bool Truncated { get; set; }

    [JsonPropertyName("elements")]
    public List<WinObservedElement> Elements { get; set; } = new List<WinObservedElement>();
}

[JsonUnmappedMemberHandling(JsonUnmappedMemberHandling.Disallow)]
public sealed class WinCandidateTarget
{
    [JsonPropertyName("target_kind")]
    public string TargetKind { get; set; } = string.Empty;

    [JsonPropertyName("pid")]
    public uint Pid { get; set; }

    [JsonPropertyName("process_start_time_100ns")]
    public ulong ProcessStartTime100ns { get; set; }

    [JsonPropertyName("hwnd")]
    public long Hwnd { get; set; }

    [JsonPropertyName("window_title")]
    public string WindowTitle { get; set; } = string.Empty;

    [JsonPropertyName("dpi")]
    public uint Dpi { get; set; }
}

[JsonUnmappedMemberHandling(JsonUnmappedMemberHandling.Disallow)]
public sealed class SessionListReport
{
    [JsonPropertyName("schema_version")]
    public uint SchemaVersion { get; set; } = 1;

    [JsonPropertyName("targets")]
    public List<WinCandidateTarget> Targets { get; set; } = new List<WinCandidateTarget>();
}

[JsonUnmappedMemberHandling(JsonUnmappedMemberHandling.Disallow)]
public sealed class SessionAttachArgs
{
    [JsonPropertyName("pid")]
    public uint Pid { get; set; }

    [JsonPropertyName("expected_start_time_100ns")]
    public ulong? ExpectedStartTime100ns { get; set; }

    [JsonPropertyName("style_pipe")]
    public string? StylePipe { get; set; }

    [JsonPropertyName("style_token")]
    public string? StyleToken { get; set; }

    [JsonPropertyName("timeout_ms")]
    public uint? TimeoutMs { get; set; }
}

[JsonUnmappedMemberHandling(JsonUnmappedMemberHandling.Disallow)]
public sealed class SessionAttachReport
{
    [JsonPropertyName("schema_version")]
    public uint SchemaVersion { get; set; } = 1;

    [JsonPropertyName("session_id")]
    public string SessionId { get; set; } = string.Empty;

    [JsonPropertyName("target_kind")]
    public string TargetKind { get; set; } = string.Empty;

    [JsonPropertyName("pid")]
    public uint Pid { get; set; }

    [JsonPropertyName("process_start_time_100ns")]
    public ulong ProcessStartTime100ns { get; set; }

    [JsonPropertyName("hwnd")]
    public long Hwnd { get; set; }

    [JsonPropertyName("dpi")]
    public uint Dpi { get; set; }

    [JsonPropertyName("scale_factor")]
    public double ScaleFactor { get; set; }

    [JsonPropertyName("observation_revision")]
    public ulong ObservationRevision { get; set; }

    [JsonPropertyName("input_lease_acquired")]
    public bool InputLeaseAcquired { get; set; }

    [JsonPropertyName("style_helper_connected")]
    public bool StyleHelperConnected { get; set; }

    [JsonPropertyName("capabilities")]
    public List<string> Capabilities { get; set; } = new List<string>();
}

[JsonUnmappedMemberHandling(JsonUnmappedMemberHandling.Disallow)]
public sealed class SessionScopedArgs
{
    [JsonPropertyName("session_id")]
    public string SessionId { get; set; } = string.Empty;

    [JsonPropertyName("timeout_ms")]
    public uint? TimeoutMs { get; set; }
}

[JsonUnmappedMemberHandling(JsonUnmappedMemberHandling.Disallow)]
public sealed class WinLocator
{
    [JsonPropertyName("kind")]
    public string Kind { get; set; } = string.Empty;

    [JsonPropertyName("automation_id")]
    public string? AutomationId { get; set; }

    [JsonPropertyName("role")]
    public string? Role { get; set; }

    [JsonPropertyName("name")]
    public string? Name { get; set; }

    [JsonPropertyName("ancestor_automation_id")]
    public string? AncestorAutomationId { get; set; }
}

[JsonUnmappedMemberHandling(JsonUnmappedMemberHandling.Disallow)]
public sealed class UiFindArgs
{
    [JsonPropertyName("session_id")]
    public string SessionId { get; set; } = string.Empty;

    [JsonPropertyName("expected_revision")]
    public ulong? ExpectedRevision { get; set; }

    [JsonPropertyName("locator")]
    public WinLocator Locator { get; set; } = new WinLocator();

    [JsonPropertyName("timeout_ms")]
    public uint? TimeoutMs { get; set; }
}

[JsonUnmappedMemberHandling(JsonUnmappedMemberHandling.Disallow)]
public sealed class UiFindReport
{
    [JsonPropertyName("schema_version")]
    public uint SchemaVersion { get; set; } = 1;

    [JsonPropertyName("status")]
    public string Status { get; set; } = string.Empty;

    [JsonPropertyName("match_count")]
    public int MatchCount { get; set; }

    [JsonPropertyName("observation_revision")]
    public ulong ObservationRevision { get; set; }

    [JsonPropertyName("element")]
    public WinObservedElement? Element { get; set; }
}

[JsonUnmappedMemberHandling(JsonUnmappedMemberHandling.Disallow)]
public sealed class UiCaptureArgs
{
    [JsonPropertyName("session_id")]
    public string SessionId { get; set; } = string.Empty;

    [JsonPropertyName("capture_id")]
    public string CaptureId { get; set; } = string.Empty;

    [JsonPropertyName("timeout_ms")]
    public uint? TimeoutMs { get; set; }
}

[JsonUnmappedMemberHandling(JsonUnmappedMemberHandling.Disallow)]
public sealed class UiCaptureReport
{
    [JsonPropertyName("schema_version")]
    public uint SchemaVersion { get; set; } = 1;

    [JsonPropertyName("session_id")]
    public string SessionId { get; set; } = string.Empty;

    [JsonPropertyName("capture_id")]
    public string CaptureId { get; set; } = string.Empty;

    [JsonPropertyName("observation_revision")]
    public ulong ObservationRevision { get; set; }

    [JsonPropertyName("dpi")]
    public uint Dpi { get; set; }

    [JsonPropertyName("scale_factor")]
    public double ScaleFactor { get; set; }

    [JsonPropertyName("window_width_px")]
    public int WindowWidthPx { get; set; }

    [JsonPropertyName("window_height_px")]
    public int WindowHeightPx { get; set; }

    [JsonPropertyName("redacted_control_count")]
    public int RedactedControlCount { get; set; }

    [JsonPropertyName("screenshot_path")]
    public string ScreenshotPath { get; set; } = string.Empty;

    [JsonPropertyName("overlay_path")]
    public string OverlayPath { get; set; } = string.Empty;
}

[JsonUnmappedMemberHandling(JsonUnmappedMemberHandling.Disallow)]
public sealed class WinInputSource
{
    [JsonPropertyName("literal")]
    public string? Literal { get; set; }

    [JsonPropertyName("secret_ref")]
    public string? SecretRef { get; set; }
}

[JsonUnmappedMemberHandling(JsonUnmappedMemberHandling.Disallow)]
public sealed class WinActionSpec
{
    [JsonPropertyName("kind")]
    public string Kind { get; set; } = string.Empty;

    [JsonPropertyName("input")]
    public WinInputSource? Input { get; set; }

    [JsonPropertyName("key")]
    public string? Key { get; set; }

    [JsonPropertyName("option_value")]
    public string? OptionValue { get; set; }

    [JsonPropertyName("checked")]
    public bool? Checked { get; set; }

    [JsonPropertyName("delta_y")]
    public int? DeltaY { get; set; }
}

[JsonUnmappedMemberHandling(JsonUnmappedMemberHandling.Disallow)]
public sealed class UiActArgs
{
    [JsonPropertyName("schema_version")]
    public uint SchemaVersion { get; set; } = 1;

    [JsonPropertyName("session_id")]
    public string SessionId { get; set; } = string.Empty;

    [JsonPropertyName("expected_revision")]
    public ulong? ExpectedRevision { get; set; }

    [JsonPropertyName("locator")]
    public WinLocator? Locator { get; set; }

    [JsonPropertyName("action")]
    public WinActionSpec Action { get; set; } = new WinActionSpec();

    [JsonPropertyName("mode")]
    public string Mode { get; set; } = "semantic";

    [JsonPropertyName("timeout_ms")]
    public uint TimeoutMs { get; set; } = 5000;
}

[JsonUnmappedMemberHandling(JsonUnmappedMemberHandling.Disallow)]
public sealed class UiActOutcome
{
    [JsonPropertyName("schema_version")]
    public uint SchemaVersion { get; set; } = 1;

    [JsonPropertyName("status")]
    public string Status { get; set; } = string.Empty;

    [JsonPropertyName("method")]
    public string Method { get; set; } = string.Empty;

    [JsonPropertyName("observation_revision")]
    public ulong ObservationRevision { get; set; }

    [JsonPropertyName("elapsed_ms")]
    public ulong ElapsedMs { get; set; }

    [JsonPropertyName("detail")]
    public string? Detail { get; set; }

    [JsonPropertyName("artifacts")]
    public List<string> Artifacts { get; set; } = new List<string>();
}

[JsonUnmappedMemberHandling(JsonUnmappedMemberHandling.Disallow)]
public sealed class UiWaitArgs
{
    [JsonPropertyName("session_id")]
    public string SessionId { get; set; } = string.Empty;

    [JsonPropertyName("predicate")]
    public string Predicate { get; set; } = string.Empty;

    [JsonPropertyName("locator")]
    public WinLocator Locator { get; set; } = new WinLocator();

    [JsonPropertyName("substring")]
    public string? Substring { get; set; }

    [JsonPropertyName("timeout_ms")]
    public uint TimeoutMs { get; set; } = 5000;
}

[JsonUnmappedMemberHandling(JsonUnmappedMemberHandling.Disallow)]
public sealed class UiWaitReport
{
    [JsonPropertyName("schema_version")]
    public uint SchemaVersion { get; set; } = 1;

    [JsonPropertyName("matched")]
    public bool Matched { get; set; }

    [JsonPropertyName("observation_revision")]
    public ulong ObservationRevision { get; set; }

    [JsonPropertyName("elapsed_ms")]
    public ulong ElapsedMs { get; set; }

    [JsonPropertyName("error")]
    public string? Error { get; set; }
}

[JsonUnmappedMemberHandling(JsonUnmappedMemberHandling.Disallow)]
public sealed class UiTrackArgs
{
    [JsonPropertyName("session_id")]
    public string SessionId { get; set; } = string.Empty;

    [JsonPropertyName("from_revision")]
    public ulong FromRevision { get; set; }
}

[JsonUnmappedMemberHandling(JsonUnmappedMemberHandling.Disallow)]
public sealed class UiTrackReport
{
    [JsonPropertyName("schema_version")]
    public uint SchemaVersion { get; set; } = 1;

    [JsonPropertyName("from_revision")]
    public ulong FromRevision { get; set; }

    [JsonPropertyName("to_revision")]
    public ulong ToRevision { get; set; }

    [JsonPropertyName("added_refs")]
    public List<string> AddedRefs { get; set; } = new List<string>();

    [JsonPropertyName("removed_refs")]
    public List<string> RemovedRefs { get; set; } = new List<string>();

    [JsonPropertyName("changed_refs")]
    public List<string> ChangedRefs { get; set; } = new List<string>();
}
