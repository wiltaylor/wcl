# wcl-lang

Read, check and edit [WCL](https://wcl.dev) files from Python. The parser and
the evaluator are the Rust crate `wcl_lang`, compiled into the package.

```python
import wcl

doc = wcl.Document.from_string("""
@document type Config { @children("server") servers: list<Server> }
@block("server") type Server {
  @inline(0) id: identifier
  @default(8080) port: u16
}
server web {}
""")
assert doc.get("servers.web.port") == 8080
```

It needs Python 3.11 or later. It is not on PyPI: build it from a checkout, as
the [Python chapter](https://wcl.dev/reference/lang_python.html) of the reference
shows.
