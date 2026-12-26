using System;
using System.Collections.Generic;
using System.IO;
using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;

namespace QaForge.TargetMcp;

internal sealed class TargetOrder
{
    public string? OperationId { get; set; }
    public bool SeededWrongTotal { get; set; }
    public string OrderId { get; set; } = string.Empty;
    public string CustomerName { get; set; } = string.Empty;
    public string Department { get; set; } = string.Empty;
    public long AmountMinor { get; set; }
    public long DiscountMinor { get; set; }
    public long SavedTotalMinor { get; set; }
}

internal sealed class TargetPersistedState
{
    public int SchemaVersion { get; set; } = 1;
    public bool Authenticated { get; set; }
    public string? AuthenticatedUser { get; set; }
    public string? LastBrokenMode { get; set; }
    public List<TargetOrder> Orders { get; set; } = new();
}

internal static class Program
{
    private const string ProtocolVersion = "2025-11-25";
    private const string ServerName = "qa-forge-target-mcp";
    private const string ServerVersion = "1.0.0";
    private const string ExpectedSyntheticUser = "qa_user";
    private const string ExpectedSyntheticPass = "SYNTHETIC_VALID_PASS_2026";
    private const int MaxRequestLineBytes = 64 * 1024;
    private const long MaxStateFileBytes = 256 * 1024;
    private const int ErrParse = -32700;
    private const int ErrInvalidRequest = -32600;
    private const int ErrMethodNotFound = -32601;
    private const int ErrInvalidParams = -32602;

    private static readonly (string Id, string Name, string Department)[] SyntheticCustomers =
    {
        ("customer-alpha-row", "Customer Alpha", "qa"),
        ("customer-beta-row", "Customer Beta", "ops"),
        ("customer-cafe-row", "Café 日本語", "qa"),
    };

    private static bool _initialized;
    private static string _statePath = string.Empty;

    public static int Main(string[] args)
    {
        _statePath = ResolveStatePath(args);
        LogStderr("info", null, null, null, $"target-mcp started state_path={_statePath}");

        using var stdin = Console.OpenStandardInput();
        using var reader = new StreamReader(stdin, new UTF8Encoding(false));

        while (true)
        {
            var (eof, tooLong, line) = ReadBoundedLine(reader, MaxRequestLineBytes);
            if (eof)
            {
                break;
            }
            if (tooLong)
            {
                WriteError(null, ErrInvalidRequest, "request exceeded 64 KiB bound");
                continue;
            }
            if (string.IsNullOrWhiteSpace(line))
            {
                continue;
            }

            HandleLine(line);
        }

        LogStderr("info", null, null, null, "target-mcp shutting down cleanly on EOF");
        return 0;
    }

    private static string ResolveStatePath(string[] args)
    {
        string? candidate = null;
        for (int i = 0; i < args.Length - 1; i++)
        {
            if (args[i] == "--state-file")
            {
                candidate = args[i + 1];
                break;
            }
        }
        candidate ??= Environment.GetEnvironmentVariable("QA_TARGET_STATE_PATH");
        if (string.IsNullOrWhiteSpace(candidate))
        {
            var pid = Environment.ProcessId;
            candidate = Path.Combine(Path.GetTempPath(), $"qa_forge_target_state_{pid}.json");
        }
        var full = Path.GetFullPath(candidate);
        if (!full.EndsWith(".json", StringComparison.OrdinalIgnoreCase))
        {
            throw new InvalidOperationException("state file path must end with .json");
        }
        var dir = Path.GetDirectoryName(full);
        if (!string.IsNullOrEmpty(dir))
        {
            Directory.CreateDirectory(dir);
        }
        return full;
    }

    private static (bool Eof, bool TooLong, string Line) ReadBoundedLine(StreamReader reader, int maxBytes)
    {
        var sb = new StringBuilder();
        int byteCount = 0;
        bool exceeded = false;
        while (true)
        {
            int ch = reader.Read();
            if (ch == -1)
            {
                return sb.Length == 0 && !exceeded ? (true, false, string.Empty) : (false, exceeded, sb.ToString());
            }
            if (ch == '\n')
            {
                return (false, exceeded, sb.ToString());
            }
            if (ch == '\r')
            {
                continue;
            }
            if (!exceeded)
            {
                byteCount += Encoding.UTF8.GetByteCount(new[] { (char)ch });
                if (byteCount > maxBytes)
                {
                    exceeded = true;
                    sb.Clear();
                }
                else
                {
                    sb.Append((char)ch);
                }
            }
        }
    }

    private static void HandleLine(string raw)
    {
        JsonDocument doc;
        try
        {
            doc = JsonDocument.Parse(raw);
        }
        catch (JsonException)
        {
            WriteError(null, ErrParse, "malformed JSON-RPC request");
            return;
        }

        using (doc)
        {
            var root = doc.RootElement;
            if (root.ValueKind != JsonValueKind.Object)
            {
                WriteError(null, ErrInvalidRequest, "JSON-RPC payload must be an object");
                return;
            }

            if (!root.TryGetProperty("jsonrpc", out var verEl) || verEl.ValueKind != JsonValueKind.String || verEl.GetString() != "2.0")
            {
                WriteError(TryGetId(root), ErrInvalidRequest, "jsonrpc must be '2.0'");
                return;
            }

            if (!root.TryGetProperty("method", out var methodEl) || methodEl.ValueKind != JsonValueKind.String)
            {
                WriteError(TryGetId(root), ErrInvalidRequest, "missing string method");
                return;
            }

            string method = methodEl.GetString()!;
            bool hasId = root.TryGetProperty("id", out var idEl);
            JsonNode? idNode = hasId ? JsonNode.Parse(idEl.GetRawText()) : null;

            if (!hasId)
            {
                // Notification: no response.
                return;
            }

            if (method == "initialize")
            {
                if (_initialized)
                {
                    WriteError(idNode, ErrInvalidRequest, "already initialized");
                    return;
                }
                _initialized = true;
                WriteResult(idNode, new JsonObject
                {
                    ["protocolVersion"] = ProtocolVersion,
                    ["capabilities"] = new JsonObject { ["tools"] = new JsonObject() },
                    ["serverInfo"] = new JsonObject
                    {
                        ["name"] = ServerName,
                        ["version"] = ServerVersion
                    }
                });
                return;
            }

            if (!_initialized)
            {
                WriteError(idNode, ErrInvalidRequest, "server not initialized");
                return;
            }

            switch (method)
            {
                case "tools/list":
                    WriteResult(idNode, new JsonObject { ["tools"] = BuildToolDefinitions() });
                    break;
                case "tools/call":
                    HandleToolCall(idNode, root);
                    break;
                default:
                    WriteError(idNode, ErrMethodNotFound, "unknown method");
                    break;
            }
        }
    }

    private static JsonArray BuildToolDefinitions()
    {
        var tools = new JsonArray
        {
            new JsonObject
            {
                ["name"] = "target_login",
                ["description"] = "Authenticate synthetic fixture user and persist session state.",
                ["inputSchema"] = new JsonObject
                {
                    ["type"] = "object",
                    ["additionalProperties"] = false,
                    ["required"] = new JsonArray("username", "password"),
                    ["properties"] = new JsonObject
                    {
                        ["username"] = new JsonObject { ["type"] = "string" },
                        ["password"] = new JsonObject { ["type"] = "string" },
                        ["run_id"] = new JsonObject { ["type"] = "string" },
                        ["step_id"] = new JsonObject { ["type"] = "string" },
                        ["trace_id"] = new JsonObject { ["type"] = "string" }
                    }
                }
            },
            new JsonObject
            {
                ["name"] = "target_search",
                ["description"] = "Search synthetic customers with optional department filter.",
                ["inputSchema"] = new JsonObject
                {
                    ["type"] = "object",
                    ["additionalProperties"] = false,
                    ["required"] = new JsonArray("query"),
                    ["properties"] = new JsonObject
                    {
                        ["query"] = new JsonObject { ["type"] = "string" },
                        ["department"] = new JsonObject { ["type"] = "string" },
                        ["run_id"] = new JsonObject { ["type"] = "string" },
                        ["step_id"] = new JsonObject { ["type"] = "string" },
                        ["trace_id"] = new JsonObject { ["type"] = "string" }
                    }
                }
            },
            new JsonObject
            {
                ["name"] = "target_submit_form",
                ["description"] = "Persist a synthetic customer order with discount rule.",
                ["inputSchema"] = new JsonObject
                {
                    ["type"] = "object",
                    ["additionalProperties"] = false,
                    ["required"] = new JsonArray("customer_name", "department", "amount_minor"),
                    ["properties"] = new JsonObject
                    {
                        ["customer_name"] = new JsonObject { ["type"] = "string" },
                        ["department"] = new JsonObject { ["type"] = "string" },
                        ["amount_minor"] = new JsonObject { ["type"] = "integer", ["minimum"] = 0 },
#if DEBUG
                        ["seed_wrong_total"] = new JsonObject { ["type"] = "boolean" },
                        ["operation_id"] = new JsonObject { ["type"] = "string", ["maxLength"] = 64 },
#endif
                        ["run_id"] = new JsonObject { ["type"] = "string" },
                        ["step_id"] = new JsonObject { ["type"] = "string" },
                        ["trace_id"] = new JsonObject { ["type"] = "string" }
                    }
                }
            }
        };
#if DEBUG
        tools.Add(new JsonObject
        {
            ["name"] = "target_seed_fault",
            ["description"] = "Test-only fault hook to seed persistence defect, crash, or malformed protocol output.",
            ["inputSchema"] = new JsonObject
            {
                ["type"] = "object",
                ["additionalProperties"] = false,
                ["required"] = new JsonArray("mode"),
                ["properties"] = new JsonObject
                {
                    ["mode"] = new JsonObject { ["type"] = "string", ["enum"] = new JsonArray("persistence_defect", "crash", "malformed") },
                    ["run_id"] = new JsonObject { ["type"] = "string" },
                    ["step_id"] = new JsonObject { ["type"] = "string" },
                    ["trace_id"] = new JsonObject { ["type"] = "string" }
                }
            }
        });
#endif
        return tools;
    }

    private static void HandleToolCall(JsonNode? idNode, JsonElement root)
    {
        if (!root.TryGetProperty("params", out var paramsEl) || paramsEl.ValueKind != JsonValueKind.Object)
        {
            WriteError(idNode, ErrInvalidParams, "tools/call requires params object");
            return;
        }
        if (!paramsEl.TryGetProperty("name", out var nameEl) || nameEl.ValueKind != JsonValueKind.String)
        {
            WriteError(idNode, ErrInvalidParams, "tools/call requires string name");
            return;
        }
        string name = nameEl.GetString()!;
        JsonElement args = paramsEl.TryGetProperty("arguments", out var argsEl) && argsEl.ValueKind == JsonValueKind.Object
            ? argsEl
            : default;

        string? runId = GetOptionalString(args, "run_id");
        string? stepId = GetOptionalString(args, "step_id");
        string? traceId = GetOptionalString(args, "trace_id");

        switch (name)
        {
            case "target_login":
                HandleLogin(idNode, args, runId, stepId, traceId);
                break;
            case "target_search":
                HandleSearch(idNode, args, runId, stepId, traceId);
                break;
            case "target_submit_form":
                HandleSubmitForm(idNode, args, runId, stepId, traceId);
                break;
#if DEBUG
            case "target_seed_fault":
                HandleSeedFault(idNode, args, runId, stepId, traceId);
                break;
#endif
            default:
                WriteError(idNode, ErrInvalidParams, "unknown tool");
                break;
        }
    }

    private static void HandleLogin(JsonNode? idNode, JsonElement args, string? runId, string? stepId, string? traceId)
    {
        string username = (GetOptionalString(args, "username") ?? string.Empty).Trim();
        string password = GetOptionalString(args, "password") ?? string.Empty;

        if (username != ExpectedSyntheticUser || password != ExpectedSyntheticPass)
        {
            LogStderr("error", runId, stepId, traceId, "invalid login rejected expected=true kind=expected_validation_rejection");
            WriteToolError(idNode, "invalid synthetic credentials");
            return;
        }

        var state = LoadState();
        state.Authenticated = true;
        state.AuthenticatedUser = username;
        SaveState(state);

        LogStderr("info", runId, stepId, traceId, $"authenticated user={username}");
        WriteToolOk(idNode, new JsonObject
        {
            ["authenticated"] = true,
            ["user"] = username
        });
    }

    private static void HandleSearch(JsonNode? idNode, JsonElement args, string? runId, string? stepId, string? traceId)
    {
        string query = (GetOptionalString(args, "query") ?? string.Empty).Trim();
        string? dept = GetOptionalString(args, "department")?.Trim();

        var matches = new JsonArray();
        foreach (var c in SyntheticCustomers)
        {
            bool deptOk = string.IsNullOrEmpty(dept) || string.Equals(c.Department, dept, StringComparison.OrdinalIgnoreCase);
            bool queryOk = string.IsNullOrEmpty(query) || c.Name.Contains(query, StringComparison.OrdinalIgnoreCase);
            if (deptOk && queryOk)
            {
                matches.Add(new JsonObject
                {
                    ["id"] = c.Id,
                    ["name"] = c.Name,
                    ["department"] = c.Department
                });
            }
        }

        LogStderr("info", runId, stepId, traceId, $"search completed count={matches.Count}");
        WriteToolOk(idNode, new JsonObject
        {
            ["count"] = matches.Count,
            ["items"] = matches
        });
    }

    private static void HandleSubmitForm(JsonNode? idNode, JsonElement args, string? runId, string? stepId, string? traceId)
    {
        string customer = (GetOptionalString(args, "customer_name") ?? string.Empty).Trim();
        string dept = (GetOptionalString(args, "department") ?? string.Empty).Trim();
        if (string.IsNullOrEmpty(customer) || string.IsNullOrEmpty(dept))
        {
            WriteToolError(idNode, "customer_name and department are required");
            return;
        }
        if (!args.TryGetProperty("amount_minor", out var amtEl) || !amtEl.TryGetInt64(out long amount) || amount < 0)
        {
            WriteToolError(idNode, "amount_minor must be a non-negative integer");
            return;
        }
#if DEBUG
        bool seedWrongTotal = args.TryGetProperty("seed_wrong_total", out var swEl) && swEl.ValueKind == JsonValueKind.True;
#else
        bool seedWrongTotal = false;
#endif

        string? operationId = GetOptionalString(args, "operation_id");
        if (operationId != null && (operationId.Length != 36 || !Guid.TryParseExact(operationId, "D", out _)))
        {
            WriteToolError(idNode, "operation_id must be a UUID");
            return;
        }
        long discount = dept == "qa" && amount >= 10_000 ? amount / 10 : 0;
        long expectedTotal = amount - discount;
        long savedTotal = seedWrongTotal ? amount : expectedTotal;

        var state = LoadState();
        var prior = operationId == null ? null : state.Orders.Find(order => order.OperationId == operationId);
        if (prior != null)
        {
            if (prior.CustomerName != customer || prior.Department != dept || prior.AmountMinor != amount ||
                prior.SeededWrongTotal != seedWrongTotal)
            {
                WriteToolError(idNode, "operation_id already belongs to a different order request");
                return;
            }
            WriteToolOk(idNode, new JsonObject
            {
                ["order_id"] = prior.OrderId,
                ["discount_minor"] = prior.DiscountMinor,
                ["display_total_minor"] = prior.AmountMinor - prior.DiscountMinor,
                ["order_count"] = state.Orders.Count
            });
            return;
        }
        string orderId = $"ord-{state.Orders.Count + 1:D3}";
        state.Orders.Add(new TargetOrder
        {
            OperationId = operationId,
            SeededWrongTotal = seedWrongTotal,
            OrderId = orderId,
            CustomerName = customer,
            Department = dept,
            AmountMinor = amount,
            DiscountMinor = discount,
            SavedTotalMinor = savedTotal
        });
        if (seedWrongTotal)
        {
            state.LastBrokenMode = "persistence_defect";
        }
        SaveState(state);

        LogStderr("info", runId, stepId, traceId, $"order persisted order_id={orderId} order_count={state.Orders.Count}");
        WriteToolOk(idNode, new JsonObject
        {
            ["order_id"] = orderId,
            ["discount_minor"] = discount,
            ["display_total_minor"] = expectedTotal,
            ["order_count"] = state.Orders.Count
        });
    }

#if DEBUG
    private static void HandleSeedFault(JsonNode? idNode, JsonElement args, string? runId, string? stepId, string? traceId)
    {
        string mode = GetOptionalString(args, "mode") ?? string.Empty;
        switch (mode)
        {
            case "persistence_defect":
                var state = LoadState();
                state.LastBrokenMode = "persistence_defect";
                SaveState(state);
                LogStderr("error", runId, stepId, traceId, "seeded persistence_defect exception kind=handled_error");
                WriteToolError(idNode, "seeded persistence failure: state write rejected");
                break;
            case "malformed":
                LogStderr("error", runId, stepId, traceId, "emitting malformed target MCP response kind=protocol_error");
                Console.Out.WriteLine("{malformed-json-frame");
                Console.Out.Flush();
                break;
            case "crash":
                LogStderr("error", runId, stepId, traceId, "target-mcp fatal crash triggered kind=process_crash exit_code=42");
                Console.Error.Flush();
                Environment.Exit(42);
                break;
            default:
                WriteError(idNode, ErrInvalidParams, "unknown fault mode");
                break;
        }
    }
#endif

    private static TargetPersistedState LoadState()
    {
        if (!File.Exists(_statePath))
        {
            return new TargetPersistedState();
        }
        var info = new FileInfo(_statePath);
        if (info.Length > MaxStateFileBytes)
        {
            throw new InvalidOperationException($"state file exceeded {MaxStateFileBytes} byte bound");
        }
        string raw = File.ReadAllText(_statePath, Encoding.UTF8);
        return JsonSerializer.Deserialize<TargetPersistedState>(raw) ?? new TargetPersistedState();
    }

    private static void SaveState(TargetPersistedState state)
    {
        string json = JsonSerializer.Serialize(state, new JsonSerializerOptions { WriteIndented = true });
        string tmp = $"{_statePath}.tmp.{Environment.ProcessId}";
        File.WriteAllText(tmp, json, new UTF8Encoding(false));
        File.Move(tmp, _statePath, overwrite: true);
    }

    private static string? GetOptionalString(JsonElement obj, string prop)
    {
        if (obj.ValueKind != JsonValueKind.Object)
        {
            return null;
        }
        if (obj.TryGetProperty(prop, out var el) && el.ValueKind == JsonValueKind.String)
        {
            return el.GetString();
        }
        return null;
    }

    private static JsonNode? TryGetId(JsonElement root)
    {
        return root.TryGetProperty("id", out var idEl) ? JsonNode.Parse(idEl.GetRawText()) : null;
    }

    private static void LogStderr(string level, string? runId, string? stepId, string? traceId, string message)
    {
        string safeMsg = message.Replace(ExpectedSyntheticPass, "[REDACTED]", StringComparison.Ordinal);
        var parts = new List<string> { $"[{level.ToUpperInvariant()}]", "[target-csharp-mcp]" };
        if (!string.IsNullOrWhiteSpace(runId)) parts.Add($"run_id={runId}");
        if (!string.IsNullOrWhiteSpace(stepId)) parts.Add($"step_id={stepId}");
        if (!string.IsNullOrWhiteSpace(traceId)) parts.Add($"trace_id={traceId}");
        parts.Add(safeMsg);
        Console.Error.WriteLine(string.Join(" ", parts));
    }

    private static void WriteResult(JsonNode? idNode, JsonObject result)
    {
        var resp = new JsonObject
        {
            ["jsonrpc"] = "2.0",
            ["id"] = idNode?.DeepClone(),
            ["result"] = result
        };
        Console.Out.WriteLine(resp.ToJsonString());
        Console.Out.Flush();
    }

    private static void WriteError(JsonNode? idNode, int code, string message)
    {
        var resp = new JsonObject
        {
            ["jsonrpc"] = "2.0",
            ["id"] = idNode?.DeepClone(),
            ["error"] = new JsonObject
            {
                ["code"] = code,
                ["message"] = message
            }
        };
        Console.Out.WriteLine(resp.ToJsonString());
        Console.Out.Flush();
    }

    private static void WriteToolOk(JsonNode? idNode, JsonObject structured)
    {
        WriteResult(idNode, new JsonObject
        {
            ["isError"] = false,
            ["structuredContent"] = structured,
            ["content"] = new JsonArray
            {
                new JsonObject
                {
                    ["type"] = "text",
                    ["text"] = structured.ToJsonString()
                }
            }
        });
    }

    private static void WriteToolError(JsonNode? idNode, string message)
    {
        WriteResult(idNode, new JsonObject
        {
            ["isError"] = true,
            ["content"] = new JsonArray
            {
                new JsonObject
                {
                    ["type"] = "text",
                    ["text"] = message
                }
            }
        });
    }
}
