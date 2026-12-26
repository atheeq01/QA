//! Read literal Vite development ports without evaluating project JavaScript.
use tree_sitter::{Node, Parser};

fn property<'a>(object: Node<'a>, key: &str, source: &[u8]) -> Option<Node<'a>> {
    if object.kind() != "object" {
        return None;
    }
    let mut found = None;
    for item in object.named_children(&mut object.walk()) {
        match item.kind() {
            "comment" => continue,
            "shorthand_property_identifier" if item.utf8_text(source).ok()? != key => continue,
            "pair" => {
                let name = item.child_by_field_name("key")?;
                if name.kind() == "computed_property_name" {
                    return None;
                }
                if name.utf8_text(source).ok()?.trim_matches(['\'', '"']) == key {
                    if found.is_some() {
                        return None;
                    }
                    found = item.child_by_field_name("value");
                }
            }
            _ => return None,
        }
    }
    found
}

fn parse_server(source: &str, read: impl FnOnce(Node<'_>, &[u8]) -> Option<u16>) -> Option<u16> {
    let mut parser = Parser::new();
    parser
        .set_language(&tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into())
        .ok()?;
    let bytes = source.as_bytes();
    let tree = parser.parse(bytes, None)?;
    let root = tree.root_node();
    if root.has_error() {
        return None;
    }
    let mut expr = root
        .named_children(&mut root.walk())
        .find(|node| {
            node.kind() == "export_statement" && node.child_by_field_name("value").is_some()
        })?
        .child_by_field_name("value")?;
    if expr.kind() == "identifier" {
        let name = expr.utf8_text(bytes).ok()?;
        let declaration = root.named_children(&mut root.walk()).find(|node| {
            node.kind() == "lexical_declaration"
                && node.child(0).is_some_and(|n| n.kind() == "const")
                && node
                    .named_child(0)
                    .and_then(|n| n.child_by_field_name("name"))
                    .and_then(|n| n.utf8_text(bytes).ok())
                    == Some(name)
        })?;
        expr = declaration.named_child(0)?.child_by_field_name("value")?;
    }
    if expr.kind() == "call_expression" {
        if expr
            .child_by_field_name("function")?
            .utf8_text(bytes)
            .ok()?
            != "defineConfig"
        {
            return None;
        }
        expr = expr.child_by_field_name("arguments")?.named_child(0)?;
    }
    if expr.kind() == "arrow_function" {
        expr = expr.child_by_field_name("body")?;
        if expr.kind() == "statement_block" {
            for statement in expr.named_children(&mut expr.walk()) {
                match statement.kind() {
                    "comment" | "lexical_declaration" => (),
                    "return_statement" => {
                        expr = statement.named_child(0)?;
                        break;
                    }
                    _ => return None,
                }
            }
        }
    }
    while matches!(
        expr.kind(),
        "parenthesized_expression" | "satisfies_expression"
    ) {
        expr = expr.named_child(0)?;
    }
    let server = property(expr, "server", bytes)?;
    read(server, bytes)
}

pub(crate) fn proxy_port(source: &str) -> Option<u16> {
    parse_server(source, |server, bytes| {
        let proxy = property(server, "proxy", bytes)?;
        if proxy.kind() != "object" {
            return None;
        }
        let mut port = None;
        for pair in proxy.named_children(&mut proxy.walk()) {
            if pair.kind() == "comment" {
                continue;
            }
            let value = pair.child_by_field_name("value")?;
            let target = if value.kind() == "object" {
                property(value, "target", bytes)?
            } else {
                value
            };
            if target.kind() != "string" {
                return None;
            }
            let url = target.utf8_text(bytes).ok()?.trim_matches(['\'', '"']);
            let (_, p, _) = super::validate_loopback_http_url(url).ok()?;
            if port.is_some_and(|previous| previous != p) {
                return None;
            }
            port = Some(p);
        }
        port
    })
}

pub(crate) fn server_port(source: &str) -> Option<u16> {
    parse_server(source, |server, bytes| {
        let port = property(server, "port", bytes)?;
        let literal = port.utf8_text(bytes).ok()?;
        if port.kind() != "number" || literal.starts_with('0') {
            return None;
        }
        literal.parse().ok()
    })
}

#[cfg(test)]
mod tests {
    use super::server_port;

    #[test]
    fn accepts_only_unambiguous_local_proxy_ports() {
        let parse = |routes: &str| {
            super::proxy_port(&format!("export default {{server:{{proxy:{{{routes}}}}}}}"))
        };
        assert_eq!(parse("'/v1':{target:'http://localhost:3201'}"), Some(3201));
        assert_eq!(
            parse("'/v1':'http://localhost:3201','/v2':'http://localhost:4401'"),
            None
        );
        assert_eq!(parse("'/v1':'http://example.invalid:3201'"), None);
        assert_eq!(parse("'/v1':process.env.REMOTE"), None);
    }

    #[test]
    fn extracts_static_port_from_define_config_object() {
        let src = r#"
import { defineConfig } from 'vite';
import react from '@vitejs/plugin-react';

export default defineConfig({
  plugins: [react()],
  server: {
    host: '127.0.0.1',
    port: 5173,
    strictPort: true,
  },
});
"#;
        assert_eq!(server_port(src), Some(5173));
    }

    #[test]
    fn extracts_static_port_from_export_default_object_with_satisfies() {
        let src = r#"
import type { UserConfig } from 'vite';

export default {
  server: {
    port: 4173,
  },
} satisfies UserConfig;
"#;
        assert_eq!(server_port(src), Some(4173));
    }

    #[test]
    fn extracts_static_port_from_arrow_and_block_define_config() {
        let expr_arrow = r#"
export default defineConfig(({ mode }) => ({
  server: { port: 3000 },
}));
"#;
        assert_eq!(server_port(expr_arrow), Some(3000));

        let block_arrow = r#"
export default defineConfig(async ({ command }) => {
  const host = '127.0.0.1';
  return {
    server: {
      host,
      port: 5174,
    },
  };
});
"#;
        assert_eq!(server_port(block_arrow), Some(5174));
    }

    #[test]
    fn extracts_static_port_from_assigned_define_config() {
        let src = r#"
const config = defineConfig({
  server: { port: 5175 },
});
export default config;
"#;
        assert_eq!(server_port(src), Some(5175));
    }

    #[test]
    fn ignores_comments_strings_templates_and_regexes() {
        let src = r#"
// export default { server: { port: 1111 } }
/*
  server: { port: 2222 }
*/
const text = "server: { port: 3333 }";
const tmpl = `server: { port: ${4444} }`;
const re = /"server":\s*\{\s*port:\s*5555\s*\}/g;

export default defineConfig({
  // port: 6666,
  server: {
    /* port: 7777, */
    port: 5173,
  },
});
"#;
        assert_eq!(server_port(src), Some(5173));
    }

    #[test]
    fn ignores_preview_hmr_and_nested_proxy_ports() {
        let only_preview_and_hmr = r#"
export default defineConfig({
  preview: {
    port: 4173,
  },
  server: {
    hmr: {
      port: 24678,
    },
    proxy: {
      '/api': {
        target: 'http://127.0.0.1:8080',
        port: 8080,
      },
    },
  },
});
"#;
        assert_eq!(server_port(only_preview_and_hmr), None);

        let with_server_port = r#"
export default defineConfig({
  preview: {
    port: 4173,
  },
  server: {
    hmr: {
      port: 24678,
    },
    port: 5176,
  },
});
"#;
        assert_eq!(server_port(with_server_port), Some(5176));
    }

    #[test]
    fn rejects_dynamic_invalid_and_ambiguous_ports() {
        let cases = [
            "export default defineConfig({ server: { port: Number(process.env.PORT) || 5173 } });",
            "export default defineConfig({ server: { port: 5173 + 1 } });",
            "export default defineConfig({ server: { port: envPort } });",
            r#"export default defineConfig({ server: { port: "5173" } });"#,
            "export default defineConfig({ server: { port: 0 } });",
            "export default defineConfig({ server: { port: 05173 } });",
            "export default defineConfig({ server: { port: 65536 } });",
            "export default defineConfig({ server: { port: -1 } });",
            "export default defineConfig({ server: { port: 5173.5 } });",
            "export default defineConfig({ server: { port: 5173, port: 5174 } });",
            "export default defineConfig({ server: { ...baseServer, port: 5173 } });",
            "export default defineConfig(({ command }) => command === 'serve' ? { server: { port: 5173 } } : { server: { port: 4173 } });",
            "export default defineConfig(({ command }) => { if (command === 'serve') { return { server: { port: 5173 } }; } return { server: { port: 4173 } }; });",
            "const other = { server: { port: 9999 } }; export default defineConfig({});",
        ];

        for case in cases {
            assert_eq!(server_port(case), None, "expected None for: {case}");
        }
    }

    #[test]
    fn supports_quoted_keys_and_max_u16() {
        let src = r#"
export default {
  "server": {
    'port': 65535
  }
};
"#;
        assert_eq!(server_port(src), Some(65535));
    }
}
