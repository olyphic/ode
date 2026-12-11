---
kind: index
status: current
---

# Guides

Start here to use ode. These documents describe implemented behavior.

- [Interface and shortcuts](interface.md): build/run, navigation, commands,
  messages, media, appearance and supported native targets.
- [Lua configuration and profiles](lua-configuration.md): modular policy, composed
  keymaps, count prefixes, profile switching, validation and explicit migration.
- [Legacy keyboard declarations](keyboard-configuration.md): TOML/JSON import
  reference and the earlier binding model.
- [Accounts and security](accounts-and-security.md): session protection, unlock,
  recovery and storage boundaries.
- [Configuration manual](../ode.5): configuration keys and examples.
- [Command-line manual](../ode.1): invocation and CLI options.

## Common tasks

| Task | Read |
| --- | --- |
| Remap shortcuts, compose keymaps or switch profiles | [Lua configuration](lua-configuration.md) |
| Find shortcuts and message actions | [Navigation and editing](interface.md#navigation-and-editing) |
| Understand search/history limits | [Loaded conversation history](interface.md#loaded-conversation-history) |
| View images or play video | [Pictures, videos and web links](interface.md#pictures-videos-and-web-links) |
| Follow the terminal theme | [Appearance](interface.md#follow-the-terminal-and-system-appearance) |
| Restore encrypted message history | [History recovery](interface.md#restore-encrypted-history) |

For upcoming features, use [Planning](../planning/README.md). For implementation
contracts, use [Architecture](../architecture/README.md).

## Contributor workflows

- [Vendored dependency maintenance](vendored-dependencies.md): verify pins, edit
  local patches, prepare Matrix/OpenTUI upgrades, and validate Rust/native compatibility.

- [Keyboard migration guidance for agents](keyboard-migration.md): investigating
  and correcting inconsistencies during the planned foundation migration. This
  is contributor guidance, not documentation of shipped keymap configuration.
