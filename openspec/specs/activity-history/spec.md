# activity-history Specification

## Purpose

Permitir consultas de longo prazo com origem verificável e permitir que o usuário controle por quanto tempo cada detalhe permanece disponível.

## Requirements

### Requirement: Retenção independente e minimização
O Clovy SHALL permitir prazos separados para texto bruto, atividade estruturada, resumos diários e mensais e memória de projeto. MUST preservar os prazos vigentes na atualização e exigir escolha explícita para ampliá-los ou manter alguma camada até exclusão. Dados estruturados que sobrevivam ao bruto MUST excluir texto, títulos, caminhos, URLs e cópias recuperáveis do original.

#### Scenario: Um ano de totais com trinta dias de texto
- **WHEN** o usuário escolhe doze meses de atividade estruturada e trinta dias de texto e consulta o segundo mês passado
- **THEN** recebe apenas os totais e referências permitidos, com aviso de origem expirada e sem trechos na busca ou em resumos
- Test: integration — expiração com relógio controlado, índice e resposta MCP

### Requirement: Memória de projeto com origem
O sistema SHALL reunir por projeto e período objetivos, decisões, entregas, bloqueios, reaberturas, participação humana e execução de agentes. Cada afirmação MUST distinguir observação, confirmação, estimativa e informação indisponível, apontando para evidências ainda permitidas. Fatos de partições distintas MUST permanecer isolados.

#### Scenario: Entrega reaberta
- **WHEN** uma execução termina e o mesmo item é reaberto no dia seguinte
- **THEN** a memória apresenta as duas etapas em ordem e distingue término de execução, entrega validada e reabertura
- Test: integration — dois dias, dois perfis e resultado contraditório

### Requirement: Exclusão e revogação coerentes
Uma exclusão explícita ou restrição de acesso SHALL ocultar de imediato a informação afetada em todas as leituras. O sistema MUST invalidar derivados e impedir que exportação, pesquisa, correções, recálculo, histórico de regras ou páginas antigas reintroduzam dados vedados.

#### Scenario: Revogar uma fonte
- **WHEN** o usuário desliga a integração que sustentava uma conclusão ou exclui um intervalo
- **THEN** a conclusão fica indisponível até recálculo, o detalhe não abre e o total é corrigido sem expor a fonte
- Test: integration — revogação durante paginação, exclusão e reabertura
