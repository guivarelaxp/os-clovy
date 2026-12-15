# Spec Delta

## ADDED Requirements

### Requirement: Prazo do histórico por perfil
O usuário SHALL poder escolher a retenção dos ditados no perfil, incluindo sete, trinta e noventa dias. O padrão MUST permanecer sete dias. Histórico, pesquisa, limpeza, resumos, ferramentas locais e MCP MUST aplicar o mesmo limite por perfil e informar o período consultável. Ampliar o prazo MUST NOT restaurar itens expirados nem alterar a validade da reinserção.

#### Scenario: Aumentar o prazo
- **WHEN** um perfil passa de sete para noventa dias e outro mantém sete
- **THEN** novos registros do primeiro continuam acessíveis após oito dias, os do segundo expiram e nenhum conteúdo antigo já vencido reaparece
- Test: integration — dois perfis, itens expirados ainda não removidos e relógio controlado

#### Scenario: Reduzir o prazo
- **WHEN** o usuário escolhe um prazo menor e vê o impacto antes de confirmar
- **THEN** cancelar preserva as preferências e confirmar oculta imediatamente o excedente inclusive por ID e em consultas já paginadas
- Test: component e integration — configuração, pesquisa, MCP e limpeza persistente
