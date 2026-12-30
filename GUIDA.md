# Moxsmith · guida rapida

## Prova sul Mac

Dalla cartella del progetto, con Rust e Cargo installati, avvia la demo.

```sh
cargo run --locked -- --demo
```

Cargo compila e avvia il programma. Il flag `--locked` usa le versioni registrate nel progetto. Il separatore `--` passa gli argomenti successivi al programma. La modalità `--demo` usa solo dati simulati.

Premi **D**, poi **Invio**. Con **E** simuli un errore al primo servizio. Con **Esc** torni alla selezione e con **Q** esci. Nella demo anche le esclusioni sono temporanee.

## Installazione da GitHub

Dopo la pubblicazione di una release, scarica dalla relativa pagina GitHub i file `moxsmith_amd64.deb` e `SHA256SUMS`. Dalla shell del nodo coordinatore, come root:

```sh
sha256sum -c SHA256SUMS && apt install ./moxsmith_amd64.deb
```

Il pacchetto contiene il binario Linux amd64 e le licenze. Non installa agenti e non avvia aggiornamenti. Per rimuoverlo usa `apt remove moxsmith`.

## Primo avvio su Proxmox VE 9

Il binario per macOS non può essere eseguito sui nodi Linux. Compila su Linux x86-64 con Rust stabile, oppure usa il risultato della procedura GitHub Actions dopo averla eseguita.

```sh
cargo build --locked --release
```

Il binario ottimizzato si trova in `target/release/moxsmith`. Copialo su un solo nodo in una posizione controllata da root, per esempio `/usr/local/sbin/moxsmith`. Per gestire gli altri nodi occorre che il coordinatore possa già collegarsi via SSH come root con la chiave del server verificata. Non occorre installare agenti o copiare il binario negli LXC.

Come primo controllo esegui da root sul coordinatore:

```sh
moxsmith --dry-run
```

Il programma controlla le risorse idonee con gli indici locali e può consultare i registri delle immagini. Non installa pacchetti e non scarica le immagini. Gli indici possono essere vecchi. Se mancano, la simulazione può fermarsi.

## Aggiornamento di Moxsmith

Dalla versione 0.2.0, ogni avvio della TUI reale controlla le release pubbliche del repository configurato in fase di compilazione. Se è disponibile una versione stabile più recente, **U** scarica il pacchetto della versione proposta, verifica checksum e metadati e avvia APT per la revisione dell'aggiornamento. **Invio** o **Esc** permettono di continuare senza aggiornare. Riavvia `moxsmith` dopo l'installazione. Il controllo non blocca l'accesso al cluster se GitHub non è raggiungibile. Non viene eseguito in demo, dry-run, status o worker.

```sh
moxsmith --check-update
```

Il controllo esplicito non installa nulla. L'aggiornamento integrato richiede il pacchetto `.deb` ufficiale e nessun job di manutenzione attivo. Il checksum verifica l'integrità dei file, non sostituisce una firma indipendente. La versione 0.1.0 richiede invece l'installazione manuale del nuovo pacchetto. Il percorso di installazione integrato va ancora provato su Proxmox.

## Selezione e conferma

1. Avvia `moxsmith` nella console web o via SSH. Le frecce muovono il cursore. **Spazio** seleziona la singola riga. Aggiornare un nodo non implica selezionare i suoi LXC.
2. **A** seleziona tutte le risorse idonee. **D** seleziona solo Docker. **X** salva subito l'esclusione della riga e dei suoi discendenti sul coordinatore. Premi **R** per rileggere l'inventario dopo aver tolto un'esclusione.
3. **P** mostra una simulazione senza aggiornare gli indici. **Invio** aggiorna gli indici dei sistemi selezionati e prepara il riepilogo. Questa operazione scrive metadati dei pacchetti.
4. Controlla pacchetti, versioni, servizi e possibili interruzioni. **S** autorizza tutte le modifiche riepilogate. **Esc** torna indietro.
5. Il primo errore blocca le operazioni successive. Le modifiche già eseguite restano applicate. Verifica gli eventuali riavvii richiesti.

## Se cade la connessione

Dopo la conferma il coordinatore avvia un lavoro temporaneo gestito da systemd. Chiudendo la TUI lasci attivo il lavoro avviato. Al rientro usa lo stesso nodo.

```sh
moxsmith --status
```

Se il problema riguarda SSH tra due nodi, il comando sul nodo remoto potrebbe essere ancora attivo. Verifica sul nodo interessato prima di riprovare.

```sh
systemctl status moxsmith-step.service
```

```sh
journalctl -u moxsmith-step --no-pager -n 100
```

L'opzione `-u` seleziona l'unità, `-n 100` limita il risultato agli ultimi cento messaggi e `--no-pager` li stampa direttamente.

## Prima di adottarlo

Questa versione è sperimentale. Provala prima in un ambiente sacrificabile con un backup ripristinabile. Verifica una simulazione, un singolo servizio Compose con healthcheck, un LXC di prova e infine un nodo. Controlla anche il comportamento dopo la chiusura del terminale. Nessun riavvio automatico. I backup PBS e le migrazioni non sono gestiti da questa versione.
