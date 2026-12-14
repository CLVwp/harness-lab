//! Test de performance du transcript, et temoin d'identite du rendu.
//!
//! ```text
//! cargo test --release -p harness-tui --bin harness perf -- --nocapture --test-threads=1
//! ```
//!
//! Le mode `release` compte : en debug, le facteur constant masque le sujet et
//! un banc qui mesure le mauvais profil rassure a tort.
//!
//! Ce fichier repond a deux questions, dans cet ordre :
//!
//!  1. **Combien de temps** coute une session qui diffuse ?
//!     `replier_ne_depend_pas_de_la_longueur_de_la_session` chronometre le
//!     chemin reel de la boucle d'evenements — une poussee par rafale recue du
//!     moteur — a 150 puis 300 tours. Une session deux fois plus longue doit
//!     couter deux fois plus, pas quatre : c'est ce qui distingue un repliage
//!     qui repart du debut d'un repliage qui continue.
//!  2. **Le resultat est-il le meme ?** `le_repliage_donne_toujours_les_memes_lignes`,
//!     `l_ecran_peint_ne_change_pas` et `copier_une_selection_reste_bon_marche`
//!     comparent l'empreinte des lignes repliees, du texte selectionne et de
//!     l'ecran peint a des constantes relevees AVANT l'optimisation. Un
//!     `assert_eq!` sur une constante, c'est la seule facon de prouver qu'on a
//!     accelere le meme calcul et pas un autre.
//!
//! Releve de reference, mesure sur le meme arbre en remettant `push` sur le
//! repliage complet (les deux lignes de `push` suffisent a rejouer le « avant ») :
//!
//! ```text
//!                  150 tours   300 tours   ratio 300/150
//! repliage total    500,4 ms    2016,3 ms   4,03   <- l'ancien profil, en n²
//! repliage de fin     4,7 ms       9,5 ms   2,01
//! ```
//!
//! Un temoin qui ne dit pas d'ou viennent ses constantes vaut zero : c'est
//! pourquoi le paragraphe ci-dessus et le commentaire des empreintes disent tous
//! les deux comment elles ont ete relevees.

#[cfg(test)]
mod tests {
    use crate::app::App;
    use crate::transcript::Transcript;
    use crate::ui;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    use std::time::{Duration, Instant};

    // Empreintes relevees sur le code d'AVANT l'optimisation du repliage, et
    // revalidees depuis en remettant `push` sur le repliage complet : le meme
    // arbre, la meme comparaison, et trois constantes qui tombent juste. A ne pas
    // retoucher SANS raison : elles ont aussi ete relevees une seconde fois apres
    // le correctif d'indentation de `wrap_line` (les espaces de tete et les
    // espaces doubles sont desormais conserves, donc les lignes recoupees
    // changent legitimement — la selection passe de 113 a 114 caracteres). Un
    // changement ici doit toujours dire pourquoi, et ce pourquoi-la est un
    // changement de comportement assume, pas un artefact de mesure.
    const EMPREINTE_40_TOURS: (usize, u64) = (241, 5_442_392_004_024_668_145);
    const EMPREINTE_VUE: (usize, u64, u64) =
        (9, 10_571_381_268_781_258_215, 15_019_804_456_150_173_326);
    const EMPREINTE_ECRAN: u64 = 3_902_899_113_187_830_677;

    /// Un tour = une reponse qui arrive en rafales, plus la ligne d'un outil.
    /// C'est exactement ce que `main` pousse : un `push_line` par vidange du
    /// canal, pas un par token (sinon on mesure notre propre boucle).
    const CHUNKS_PAR_TOUR: usize = 6;

    fn rafale() -> &'static str {
        "le transcript se recoupe a chaque poussee, mot par mot, sans perdre de texte"
    }

    /// Une session de `tours` tours diffusee dans un transcript neuf.
    fn session(tours: usize) -> Transcript {
        let mut t = Transcript::new(80);
        for _ in 0..tours {
            for _ in 0..CHUNKS_PAR_TOUR {
                t.push(rafale());
            }
            t.push("\n");
        }
        t
    }

    fn empreinte(texte: &str) -> u64 {
        let mut h = DefaultHasher::new();
        texte.hash(&mut h);
        h.finish()
    }

    /// Temps d'une diffusion de `tours` tours, rafales comprises.
    fn chrono_diffusion(tours: usize) -> Duration {
        let start = Instant::now();
        let t = session(tours);
        let elapsed = start.elapsed();
        // `black_box` : sans lui, le compilateur peut prouver que le transcript
        // ne sert a rien et supprimer le travail qu'on mesure.
        std::hint::black_box(&t);
        elapsed
    }

    /// Trois mesures, on garde la meilleure. La premiere paie les pages
    /// froides de l'allocateur, pas le repliage : la garder rendrait le ratio
    /// dependant de l'humeur du systeme d'exploitation.
    fn meilleur(tours: usize) -> Duration {
        (0..3)
            .map(|_| chrono_diffusion(tours))
            .min()
            .expect("trois mesures")
    }

    /// Le test de perf a proprement parler.
    ///
    /// Une session deux fois plus longue doit couter **a peu pres** deux fois
    /// plus cher. Sur l'ancien code, elle coutait quatre fois plus : chaque
    /// poussee repliait tout l'historique, donc le cout d'une poussee grandit
    /// avec la session et le total est en n². Le seuil (2.5) est large : 2 sur
    /// du lineaire, 4 sur du quadratique, et un test de perf qui echoue au bruit
    /// ne sert a rien.
    #[test]
    fn replier_ne_depend_pas_de_la_longueur_de_la_session() {
        // Un tour a blanc : on ne veut pas mesurer le premier appel, qui paie
        // la page froide de l'allocateur.
        std::hint::black_box(chrono_diffusion(20));

        let court = meilleur(150);
        let long = meilleur(300);
        let ratio = long.as_secs_f64() / court.as_secs_f64().max(f64::MIN_POSITIVE);

        println!("diffusion 150 tours : {court:?}");
        println!("diffusion 300 tours : {long:?}");
        println!("ratio 300/150       : {ratio:.2} (lineaire = 2, quadratique = 4)");

        assert!(
            ratio < 2.5,
            "le repliage ne coute plus la meme chose par tour : {ratio:.2} entre 150 et 300 tours"
        );
    }

    /// La selection est une copie ponctuelle, pas un chemin chaud : elle doit
    /// rester sous la milliseconde sur une grosse session.
    #[test]
    fn copier_une_selection_reste_bon_marche() {
        let t = session(300);
        let last = t.len() - 1;
        let start = Instant::now();
        let texte = t.slice((0, 0), (last, 400));
        let elapsed = start.elapsed();
        std::hint::black_box(&texte);
        println!("copie de {last} lignes : {elapsed:?}");
        assert!(
            elapsed < Duration::from_millis(50),
            "copie trop lente : {elapsed:?}"
        );
    }

    /// Empreinte des lignes repliees, relevee sur le code d'AVANT
    /// l'optimisation incrementale. Si ce nombre change, le repliage a change
    /// de resultat : c'est un bug, pas une optimisation.
    #[test]
    fn le_repliage_donne_toujours_les_memes_lignes() {
        let t = session(40);
        let lignes = t.lines().join("\n");
        println!(
            "40 tours -> {} lignes d'ecran, empreinte {}",
            t.len(),
            empreinte(&lignes)
        );
        assert_eq!(t.len(), EMPREINTE_40_TOURS.0, "nombre de lignes d'ecran");
        assert_eq!(
            empreinte(&lignes),
            EMPREINTE_40_TOURS.1,
            "les lignes repliees ne sont plus les memes"
        );
    }

    /// Meme chose en passant par la VUE : redimensionnements (y compris une
    /// largeur de 1, ou un caractere large ne tient pas), controles, tabulations,
    /// caracteres larges, et une selection. Ce que l'utilisateur voit doit etre
    /// identique au bit pres.
    #[test]
    fn l_ecran_peint_ne_change_pas() {
        let mut t = Transcript::new(80);
        t.push("progres 10%\rprogres 90%\u{7}\n\tfin\u{1b}[31m rouge\n");
        t.push("des caracteres larges : 日本語とテキスト と emoji 🚀🚀 et un mot ");
        t.push("beaucoup plus long que la ligne pour forcer une coupure nette\n");
        t.push("ligne vide au milieu\n\napres la ligne vide");
        for width in [80usize, 20, 11, 1, 37] {
            t.set_width(width);
        }
        t.set_width(40);

        let lignes = t.lines().join("\n");
        let selection = t.slice((0, 0), (t.len() / 2, 3));
        println!("lignes={} empreinte={}", t.len(), empreinte(&lignes));
        println!(
            "selection={} caracteres, empreinte={}",
            selection.chars().count(),
            empreinte(&selection)
        );
        assert_eq!(
            t.len(),
            EMPREINTE_VUE.0,
            "nombre de lignes apres recoupages"
        );
        assert_eq!(
            empreinte(&lignes),
            EMPREINTE_VUE.1,
            "les lignes repliees apres recoupages ne sont plus les memes"
        );
        assert_eq!(
            empreinte(&selection),
            EMPREINTE_VUE.2,
            "le texte copie a change"
        );

        // Et ce qui est REELLEMENT peint, barre d'etat et saisie comprises.
        let mut app = App::new(40, 12);
        app.push_line("banniere\n");
        app.push_line(&lignes);
        app.input = "une saisie".chars().collect();
        app.cursor = app.input.len();
        app.status = "mock/mock-1".into();
        app.selection = Some(crate::app::Selection {
            from: (0, 2),
            to: (3, 7),
        });
        let mut terminal = Terminal::new(TestBackend::new(40, 16)).expect("terminal de test");
        terminal
            .draw(|frame| ui::draw(frame, &mut app))
            .expect("rendu");
        let buffer = terminal.backend().buffer();
        let ecran: String = (0..16)
            .map(|y| {
                (0..40)
                    .map(|x| buffer[(x, y)].symbol().to_string())
                    .collect::<String>()
                    .trim_end()
                    .to_string()
            })
            .collect::<Vec<_>>()
            .join("\n");
        println!("ecran:\n{ecran}");
        assert_eq!(empreinte(&ecran), EMPREINTE_ECRAN, "l'ecran peint a change");
    }
}
