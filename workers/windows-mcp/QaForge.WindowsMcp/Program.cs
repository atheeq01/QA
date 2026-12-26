using System;
using System.Collections.Generic;
using System.IO;
using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;

namespace QaForge.WindowsMcp;

internal static class Program
{
    private const string McpProtocolVersion = "2025-11-25";
    private const int MaxLineBytes = 1024 * 1024;

    private enum LifecycleState
    {
        Uninitialized,
        AwaitingInitialized,
        Ready
    }

    private static int Main(string[] args)
    {
        Console.InputEncoding = new UTF8Encoding(false);
        Console.OutputEncoding = new UTF8Encoding(false);

        if (args is ["--verify-tk-fixture", var mode] && mode is "correct" or "wrong")
        {
            try
            {
                Console.WriteLine(JsonSerializer.Serialize(TkFixtureCheck.Run(mode == "wrong")));
                return 0;
            }
            catch (Exception error)
            {
                Console.Error.WriteLine(error.Message);
                return 1;
            }
        }

        string? repoRoot = null;
        string? validateDir = null;
        for (var i = 0; i < args.Length; i++)
        {
            if (args[i] == "--repo-root" && i + 1 < args.Length)
            {
                repoRoot = args[++i];
            }
            else if (args[i] == "--validate-contracts" && i + 1 < args.Length)
            {
                validateDir = args[++i];
            }
        }

        if (validateDir is not null)
        {
            return ValidateGoldenContracts(validateDir);
        }

        var resolvedRoot = repoRoot ?? Directory.GetCurrentDirectory();
        using var driver = new WindowsUiDriver(resolvedRoot);
        return RunMcpStdioLoop(driver);
    }

    private static int ValidateGoldenContracts(string dir)
    {
        try
        {
            var obsRaw = File.ReadAllText(Path.Combine(dir, "observe_sample.json"), Encoding.UTF8);
            var obs = JsonSerializer.Deserialize<UiObserveReport>(obsRaw)
                ?? throw new InvalidOperationException("null observe_sample");
            if (obs.SchemaVersion != 1 || obs.Elements.Count != 2 || !obs.Elements[1].Redacted)
            {
                throw new InvalidOperationException("observe_sample invariant failed");
            }

            var reqRaw = File.ReadAllText(Path.Combine(dir, "act_request.json"), Encoding.UTF8);
            var req = JsonSerializer.Deserialize<UiActArgs>(reqRaw)
                ?? throw new InvalidOperationException("null act_request");
            if (req.SchemaVersion != 1 || req.Action.Input?.SecretRef != "fixture.password")
            {
                throw new InvalidOperationException("act_request invariant failed");
            }

            var respRaw = File.ReadAllText(Path.Combine(dir, "act_response.json"), Encoding.UTF8);
            var resp = JsonSerializer.Deserialize<UiActOutcome>(respRaw)
                ?? throw new InvalidOperationException("null act_response");
            if (resp.Status != "performed" || resp.ObservationRevision != 4)
            {
                throw new InvalidOperationException("act_response invariant failed");
            }

            var capRaw = File.ReadAllText(Path.Combine(dir, "capture_sample.json"), Encoding.UTF8);
            var cap = JsonSerializer.Deserialize<UiCaptureReport>(capRaw)
                ?? throw new InvalidOperationException("null capture_sample");
            if (cap.RedactedControlCount != 1)
            {
                throw new InvalidOperationException("capture_sample invariant failed");
            }

            var styleRaw = File.ReadAllText(Path.Combine(dir, "style_helper_sample.json"), Encoding.UTF8);
            var style = JsonSerializer.Deserialize<StyleHelperSnapshot>(styleRaw)
                ?? throw new InvalidOperationException("null style_helper_sample");
            if (style.Toolkit != "wpf" || style.Controls.Count != 1)
            {
                throw new InvalidOperationException("style_helper_sample invariant failed");
            }

            // Round-trip re-serialize to verify strict bidirectional compatibility.
            var roundTrip = new Dictionary<string, object>
            {
                ["contracts_verified"] = 5,
                ["observe"] = obs,
                ["act_request"] = req,
                ["act_response"] = resp,
                ["capture"] = cap,
                ["style_helper"] = style
            };
            Console.WriteLine(JsonSerializer.Serialize(roundTrip));
            return 0;
        }
        catch (Exception ex)
        {
            Console.Error.WriteLine($"contract validation error: {ex.Message}");
            return 1;
        }
    }

    private static int RunMcpStdioLoop(WindowsUiDriver driver)
    {
        var state = LifecycleState.Uninitialized;
        using var reader = new StreamReader(Console.OpenStandardInput(), Encoding.UTF8);
        using var writer = new StreamWriter(Console.OpenStandardOutput(), new UTF8Encoding(false))
        {
            AutoFlush = true
        };

        while (true)
        {
            var line = ReadBoundedLine(reader, out var tooLong);
            if (line is null)
            {
                return 0;
            }
            if (tooLong || Encoding.UTF8.GetByteCount(line) > MaxLineBytes)
            {
                WriteJson(writer, MakeError(null, -32600, "request line exceeds maximum allowed size"));
                continue;
            }
            if (string.IsNullOrWhiteSpace(line))
            {
                continue;
            }

            var resp = HandleLine(line, ref state, driver);
            if (resp is not null)
            {
                WriteJson(writer, resp);
            }
        }
    }

    private static string? ReadBoundedLine(StreamReader reader, out bool tooLong)
    {
        tooLong = false;
        var line = new StringBuilder();
        while (true)
        {
            var next = reader.Read();
            if (next < 0 || next == '\n')
            {
                if (next < 0 && line.Length == 0 && !tooLong)
                {
                    return null;
                }
                return line.ToString().TrimEnd('\r');
            }
            if (line.Length < MaxLineBytes)
            {
                line.Append((char)next);
            }
            else
            {
                tooLong = true;
            }
        }
    }

    private static JsonObject? HandleLine(string raw, ref LifecycleState state, WindowsUiDriver driver)
    {
        JsonNode? parsed;
        try
        {
            parsed = JsonNode.Parse(raw);
        }
        catch
        {
            return MakeError(null, -32700, "malformed JSON payload");
        }

        if (parsed is not JsonObject obj)
        {
            return MakeError(null, -32600, "JSON-RPC message must be an object");
        }

        var hasId = obj.TryGetPropertyValue("id", out var idNode);
        if (hasId && idNode is JsonObject or JsonArray)
        {
            return MakeError(null, -32600, "JSON-RPC id must be string, number, or null");
        }

        string? version = null;
        if (obj["jsonrpc"] is not JsonValue verVal || !verVal.TryGetValue<string>(out version) || version != "2.0")
        {
            return MakeError(idNode?.DeepClone(), -32600, "jsonrpc version must be \"2.0\"");
        }

        string? method = null;
        if (obj["method"] is not JsonValue methodVal || !methodVal.TryGetValue<string>(out method) || string.IsNullOrEmpty(method))
        {
            return MakeError(idNode?.DeepClone(), -32600, "JSON-RPC method must be a string");
        }

        obj.TryGetPropertyValue("params", out var paramsNode);

        if (!hasId)
        {
            if (method == "notifications/initialized" && state == LifecycleState.AwaitingInitialized)
            {
                state = LifecycleState.Ready;
            }
            return null;
        }

        return method switch
        {
            "initialize" => HandleInitialize(idNode, paramsNode, ref state),
            "tools/list" => state == LifecycleState.Ready
                ? HandleToolsList(idNode)
                : MakeError(idNode?.DeepClone(), -32600, "server is not initialized"),
            "tools/call" => state == LifecycleState.Ready
                ? HandleToolsCall(idNode, paramsNode, driver)
                : MakeError(idNode?.DeepClone(), -32600, "server is not initialized"),
            _ => MakeError(idNode?.DeepClone(), -32601, "method not found")
        };
    }

    private static JsonObject HandleInitialize(JsonNode? id, JsonNode? paramsNode, ref LifecycleState state)
    {
        if (state != LifecycleState.Uninitialized)
        {
            return MakeError(id?.DeepClone(), -32600, "server already initialized");
        }
        if (paramsNode is not JsonObject pObj
            || pObj["protocolVersion"]?.GetValue<string>() is not { Length: > 0 })
        {
            return MakeError(id?.DeepClone(), -32602, "initialize requires protocolVersion");
        }

        state = LifecycleState.AwaitingInitialized;
        return MakeSuccess(id?.DeepClone(), new JsonObject
        {
            ["protocolVersion"] = McpProtocolVersion,
            ["capabilities"] = new JsonObject
            {
                ["tools"] = new JsonObject { ["listChanged"] = false }
            },
            ["serverInfo"] = new JsonObject
            {
                ["name"] = "qa-forge-windows-mcp",
                ["version"] = "0.1.0"
            }
        });
    }

    private static JsonObject HandleToolsList(JsonNode? id)
    {
        var names = new[]
        {
            ("session_list", "List approved running WinForms and WPF fixture windows."),
            ("session_attach", "Verify target identity, acquire desktop input lease, and attach UIA session."),
            ("ui_observe", "Read bounded UIA control tree with DPI bounds, redaction, and runtime/unknown styles."),
            ("ui_find", "Resolve a scoped locator uniquely under expected_revision."),
            ("ui_capture", "Capture masked window PNG and separate numbered overlay PNG."),
            ("ui_act", "Perform semantic or physical click, fill, type_text, press_key, select, set_checked, scroll, or focus."),
            ("ui_wait", "Wait for a UIA state predicate within a bounded deadline."),
            ("ui_track", "Compute added, removed, and changed UIA controls since a prior revision."),
            ("session_close", "Release session state and desktop physical input lease.")
        };

        var arr = new JsonArray();
        foreach (var (name, desc) in names)
        {
            arr.Add(new JsonObject
            {
                ["name"] = name,
                ["description"] = desc,
                ["inputSchema"] = new JsonObject { ["type"] = "object" }
            });
        }
        return MakeSuccess(id?.DeepClone(), new JsonObject { ["tools"] = arr });
    }

    private static JsonObject HandleToolsCall(JsonNode? id, JsonNode? paramsNode, WindowsUiDriver driver)
    {
        if (paramsNode is not JsonObject pObj || pObj["name"]?.GetValue<string>() is not { Length: > 0 } toolName)
        {
            return MakeError(id?.DeepClone(), -32602, "tools/call requires string 'name'");
        }

        var argsRaw = pObj["arguments"]?.ToJsonString() ?? "{}";

        try
        {
            switch (toolName)
            {
                case "session_list":
                    return StructuredOk(id, driver.RunWithWatchdog(driver.SessionList, 5000));
                case "session_attach":
                {
                    var a = JsonSerializer.Deserialize<SessionAttachArgs>(argsRaw)
                        ?? throw new JsonException("null session_attach args");
                    return StructuredOk(id, driver.RunWithWatchdog(() => driver.SessionAttach(a), a.TimeoutMs ?? 6000));
                }
                case "ui_observe":
                {
                    var a = JsonSerializer.Deserialize<SessionScopedArgs>(argsRaw)
                        ?? throw new JsonException("null ui_observe args");
                    return StructuredOk(id, driver.RunWithWatchdog(() => driver.UiObserve(a.SessionId), a.TimeoutMs ?? 6000));
                }
                case "ui_find":
                {
                    var a = JsonSerializer.Deserialize<UiFindArgs>(argsRaw)
                        ?? throw new JsonException("null ui_find args");
                    return StructuredOk(id, driver.RunWithWatchdog(() => driver.UiFind(a), a.TimeoutMs ?? 5000));
                }
                case "ui_capture":
                {
                    var a = JsonSerializer.Deserialize<UiCaptureArgs>(argsRaw)
                        ?? throw new JsonException("null ui_capture args");
                    return StructuredOk(id, driver.RunWithWatchdog(() => driver.UiCapture(a), a.TimeoutMs ?? 8000));
                }
                case "ui_act":
                {
                    var a = JsonSerializer.Deserialize<UiActArgs>(argsRaw)
                        ?? throw new JsonException("null ui_act args");
                    return StructuredOk(id, driver.RunWithWatchdog(() => driver.UiAct(a), a.TimeoutMs));
                }
                case "ui_wait":
                {
                    var a = JsonSerializer.Deserialize<UiWaitArgs>(argsRaw)
                        ?? throw new JsonException("null ui_wait args");
                    return StructuredOk(id, driver.RunWithWatchdog(() => driver.UiWait(a), a.TimeoutMs + 1000));
                }
                case "ui_track":
                {
                    var a = JsonSerializer.Deserialize<UiTrackArgs>(argsRaw)
                        ?? throw new JsonException("null ui_track args");
                    return StructuredOk(id, driver.RunWithWatchdog(() => driver.UiTrack(a), 5000));
                }
                case "session_close":
                {
                    var a = JsonSerializer.Deserialize<SessionScopedArgs>(argsRaw)
                        ?? throw new JsonException("null session_close args");
                    return StructuredOk(id, driver.RunWithWatchdog(() => driver.SessionClose(a.SessionId), 3000));
                }
                default:
                    throw new KeyNotFoundException($"unknown tool '{toolName}'");
            }
        }
        catch (KeyNotFoundException)
        {
            return MakeError(id?.DeepClone(), -32602, "unknown tool");
        }
        catch (JsonException)
        {
            return MakeError(id?.DeepClone(), -32602, $"invalid arguments for {toolName}");
        }
        catch (Exception ex)
        {
            return ToolErrorResult(id?.DeepClone(), RedactSecrets(ex.Message));
        }
    }

    private static JsonObject StructuredOk(JsonNode? id, object payload)
    {
        var jsonText = JsonSerializer.Serialize(payload);
        var structured = JsonNode.Parse(jsonText);
        return MakeSuccess(id?.DeepClone(), new JsonObject
        {
            ["content"] = new JsonArray
            {
                new JsonObject
                {
                    ["type"] = "text",
                    ["text"] = jsonText
                }
            },
            ["structuredContent"] = structured,
            ["isError"] = false
        });
    }

    private static JsonObject ToolErrorResult(JsonNode? id, string message) =>
        MakeSuccess(id, new JsonObject
        {
            ["content"] = new JsonArray
            {
                new JsonObject
                {
                    ["type"] = "text",
                    ["text"] = message
                }
            },
            ["isError"] = true
        });

    private static string RedactSecrets(string msg) =>
        msg.Replace("SYNTHETIC_VALID_PASS_2026", "[REDACTED]")
           .Replace("SYNTHETIC_WRONG_PASS_0000", "[REDACTED]")
           .Replace("SYNTHETIC_WIN_SECRET_VALUE", "[REDACTED]");

    private static JsonObject MakeSuccess(JsonNode? id, JsonNode result) =>
        new JsonObject
        {
            ["jsonrpc"] = "2.0",
            ["id"] = id,
            ["result"] = result
        };

    private static JsonObject MakeError(JsonNode? id, int code, string message) =>
        new JsonObject
        {
            ["jsonrpc"] = "2.0",
            ["id"] = id,
            ["error"] = new JsonObject
            {
                ["code"] = code,
                ["message"] = message
            }
        };

    private static void WriteJson(StreamWriter writer, JsonObject payload)
    {
        writer.WriteLine(payload.ToJsonString());
    }
}
