# Developers: gli avvisi dell'analisi nella sidebar

Data: 2026-11-29. Stato: approccio A scelto dal proprietario, implementato. Dimensione: modifica piccola.

## Perché

In Developers gli avvisi dell'analisi (cartelle illeggibili, indice vecchio, sessioni non lette)
compaiono in riquadri sopra la lista: occupano lo spazio, ne mostrano due e nascondono il resto
(sul PC del proprietario 38 righe), e fanno confusione.

## Cosa cambia

- Sotto le categorie della sidebar di Developers compare la riga **`Warnings`** con il numero,
  solo se ce ne sono. Un clic apre il pannello a destra (quello di `Details`) con titolo
  `Warnings` e l'elenco completo, una riga per avviso, con il testo selezionabile per copiarlo.
- In cima alla lista restano solo: gli errori, i rifiuti dopo un'azione (per esempio "The analysis
  is too old" o "Copies can be looked at for now") e l'avviso che l'analisi dei progetti è fallita.
- Gli avvisi della ricerca di copie (per esempio il tetto dei 60 s) vanno nello stesso elenco.
- A finestra stretta, quando la sidebar è ridotta a icone, la riga resta come icona di avviso.

Non obiettivi: raggruppare o riscrivere i testi degli avvisi; un centro notifiche per le altre
sezioni (`Cleanup` e `Registry` oggi non hanno avvisi di massa); ricordare gli avvisi letti.

## Approcci

- **A. Riga nella sidebar (scelto dal proprietario).** Componenti che Sigrid ha già (una voce di
  sidebar e il pannello); il numero resta in vista; non copre la lista.
- **B. Campanella con numero e riquadro sopra la lista.** Scartato: copre la lista mentre è
  aperto, e la riga del titolo è già affollata a finestra stretta.

## Come (scelte di Claude)

- Il motore decide cosa è avviso dell'analisi e cosa resta in cima: la vista (`SectionView`) ha un
  campo nuovo `warnings` (elenco di righe); `notices` tiene il resto. La pagina non decide.
- La riga è una voce a sé sotto le categorie, non in fondo alla sidebar: il piede della sidebar di
  Sigrid sparisce quando è ridotta a icone.
- Il pannello a destra è uno solo: aprire gli avvisi chiude `Details` o `Options`, e viceversa.

## Verifica

Test del motore sulla vista (cosa va in `warnings` e cosa in `notices`), test della pagina sul
pannello; Verify (`imago-check`, `sigrid-check`, fumo a 4 larghezze); prova sulla finestra vera.
