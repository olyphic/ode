# Lua editor library

These generated LuaLS modules describe the startup configuration API. Add this
directory to LuaLS's `workspace.library` for `require("ode")` completion, known
setting paths, contexts/actions, scoped builder methods and option hints.

Do not put these files in the runtime configuration module path or execute them.
They deliberately fail if loaded as scripts. The runtime supplies its own host
modules. They describe the standard build; regenerate for a custom feature build.

Regenerate from the workspace root after building ode:

```sh
target/debug/ode config lua-types > docs/lua/ode.lua
target/debug/ode config lua-types --module ode.keys > docs/lua/ode/keys.lua
target/debug/ode config lua-types --module ode.environment > docs/lua/ode/environment.lua
```

`ode config schema` and `ode config actions` expose the same validation metadata
without loading a user's config or opening account data. LuaLS completion and
known-name checking are useful, but its overload handling does not reliably
correlate each dotted setting path with the supplied value type. `ode config check`
is authoritative for values, action arguments and coherent binding compositions.


Custom composer callbacks also receive method/context hints. User action IDs are
strings in the `user.` namespace and validated at runtime. LuaLS cannot infer a
callback's scalar argument type from the separate options table, so that callback
argument is intentionally annotated `any`; the declared type/default/bounds are
checked by ode before activation and invocation. This avoids false editor errors
for valid string insertion callbacks without claiming stronger static checking.
