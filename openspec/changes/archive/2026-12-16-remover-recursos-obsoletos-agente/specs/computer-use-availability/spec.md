## REMOVED Requirements

### Requirement: Disponibilidade só local
**Reason**: O subsistema de uso do computador (`computer-use`, `agent-desktop` e `Clovy Computer Use Driver`) foi retirado do Clovy por decisão do dono.
**Migration**: O aplicativo deixa de empacotar, iniciar ou exibir controles de uso do computador; o instalador e o bundle não incluem `clovy-computer-use-driver` nem `agent-desktop`.

### Requirement: Só pelos CLIs com MCP do Clovy
**Reason**: A ferramenta MCP `computer_use` foi retirada junto com o subsistema de uso do computador.
**Migration**: Chamadas à ferramenta `computer_use` retornam erro de ferramenta indisponível conforme `clovy-mcp-server`.
