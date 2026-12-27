# Páginas de teste do motor

Páginas locais que medem o que o motor suporta, usadas como regressão:

| Página | O que testa |
|---|---|
| `js.html` | 53 APIs de JavaScript (linguagem, `Intl`, DOM, Web Components, `fetch`, módulos, `Worker`...). Escreve `RESUMO n/53` no log |
| `grid.html` | CSS Grid: áreas nomeadas, `span`, linhas numeradas, `auto-fill` + `minmax`, alinhamento, fluxo por colunas |
| `css.html` | `aspect-ratio`, `object-fit`, `height: N%`, o "truque do padding" (`height: 0; padding-bottom: N%`) |

Rodar (precisa de um servidor HTTP local, o motor não abre `file:`):

```sh
cd tests/pages && python -m http.server 8765
vela --privado http://127.0.0.1:8765/js.html --log js.log --captura js.bmp --espera 10000
grep RESUMO js.log          # esperado: RESUMO 53/53
```

`grid.html` e `css.html` se conferem pela captura: cada título diz o tamanho
e a posição esperados.
