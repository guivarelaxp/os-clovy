# activity-exchange Specification

## Purpose

Comparar um histórico externo com o do Clovy e oferecer consultas portáteis sem conceder acesso direto ao banco pessoal.

## Requirements

### Requirement: Comparação local antes da importação
O usuário SHALL poder escolher um CSV exportado pelo Trace 0.2.1, confirmar dispositivo, fuso e período e obter uma prévia local de concordância por app, divergências, sobreposição, erros, duplicatas e tempo potencialmente recuperável. MUST ser possível cancelar sem persistência. O Clovy MUST NOT procurar bancos de terceiros ou iniciar o Trace sozinho.

#### Scenario: Comparar sem gravar
- **WHEN** o arquivo contém nomes com vírgulas, horários com fuso, duração inválida e uma linha já observada
- **THEN** a prévia preserva as colunas, informa as rejeições, compara apenas o tempo comum e cancelar deixa o histórico intacto
- Test: integration — CSV sintético com aspas, mudança de dia e linha repetida

### Requirement: Complemento rastreável e reversível
Somente após confirmação do lote o Clovy SHALL preencher partes desconhecidas elegíveis como fonte externa identificada. MUST priorizar dados locais e correções, respeitar retenção, pausas, exclusões e exclusões definitivas, rejeitar contexto inseguro e admitir desfazer. Importação MUST NOT elevar a cobertura nativa nem contar como interação humana comprovada.

#### Scenario: Reimportação parcial
- **WHEN** há dez minutos locais e o Trace relata os mesmos dez mais cinco elegíveis
- **THEN** o total combinado é quinze, a cobertura local continua dez, repetir o arquivo acrescenta zero e desfazer elimina apenas os cinco importados e derivados exclusivos
- Test: integration — dois lotes, falha no meio da transação e restauração

### Requirement: Consultas portáteis somente leitura
A linha de comando SHALL consultar relatório, eventos, sessões e etiquetas por período, app, projeto e etiqueta em texto, JSON e CSV. MUST usar a autorização local e os mesmos limites de acesso, exclusões e totais da interface. O CSV MUST proteger contra fórmulas e o modo padrão MUST omitir conteúdo bruto.

#### Scenario: Exportação paginada
- **WHEN** o cliente exporta mais de 300 registros, incluindo rótulo iniciado por sinal de igual
- **THEN** percorre todas as páginas sem perder registros, sinaliza erro parcial e produz célula segura, sem alterar o histórico
- Test: e2e — processo CLI sobre relay de teste com JSON e CSV
