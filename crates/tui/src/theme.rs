use ratatui::style::{Color, Style};

pub struct Theme {
    pub name: &'static str,
    pub description: &'static str,
    pub bg: Color,
    pub panel: Color,
    pub field: Color,
    pub ink: Color,
    pub accent: Style,
    pub muted: Style,
    pub selected: Color,
    pub added: Color,
    pub removed: Color,
    pub hunk: Color,
}

impl Theme {
    pub fn find(name: &str) -> Option<&'static Self> {
        THEMES.iter().find(|t| t.name.eq_ignore_ascii_case(name))
    }

    fn new(name: &'static str, description: &'static str, colors: [u32; 10]) -> Self {
        let [
            bg,
            panel,
            field,
            ink,
            accent,
            muted,
            selected,
            added,
            removed,
            hunk,
        ] = colors.map(|value| {
            let [_, r, g, b] = value.to_be_bytes();
            Color::Rgb(r, g, b)
        });
        Self {
            name,
            description,
            bg,
            panel,
            field,
            ink,
            accent: Style::default().fg(accent),
            muted: Style::default().fg(muted),
            selected,
            added,
            removed,
            hunk,
        }
    }
}

// Fond, colonne, saisie, texte, accent, secondaire, sélection, ajout, retrait, hunk.
#[rustfmt::skip]
pub static THEMES:std::sync::LazyLock<[Theme;10]>=std::sync::LazyLock::new(||[
    Theme::new("Menthe","Ardoise et vert d’eau", [0x10141a,0x171d25,0x1f2731,0xe2e8f0,0x6fddc1,0x97a6b9,0x214142,0x78c878,0xe67878,0x78aadc]),
    Theme::new("Minuit","Bleu nuit et cobalt", [0x0b1021,0x111932,0x192442,0xe2eaff,0x91bcff,0xa0aed1,0x243b66,0x70e2ae,0xff909e,0xb7a6ff]),
    Theme::new("Prune","Aubergine et lilas", [0x191320,0x231b2f,0x30253e,0xf5ebff,0xdab1ff,0xbcaacb,0x49335f,0x94dbaf,0xff92ac,0x93caff]),
    Theme::new("Braise","Charbon et ambre", [0x191511,0x241d17,0x31271e,0xf6ecdf,0xffb76b,0xc0ad98,0x51371e,0xb4dc80,0xff8a80,0x9acafa]),
    Theme::new("Forêt","Sapin et fougère", [0x0d1915,0x14241d,0x1c3028,0xe0f3e7,0xb3df84,0x9abaaa,0x30482e,0x80e6bc,0xff9985,0x84cdec]),
    Theme::new("Carbone","Noir à contraste élevé", [0x000000,0x101010,0x1c1c1c,0xffffff,0xffe66d,0xc6c6c6,0x383838,0x78ff99,0xff8383,0x75dfff]),
    Theme::new("Lagune","Pétrole et cyan", [0x081a24,0x102632,0x163342,0xdff6fc,0x55e6f4,0x9ebcc8,0x184758,0x92eabd,0xff9d95,0xb2b5ff]),
    Theme::new("Papier","Ivoire et encre", [0xfaf7ef,0xf1ede3,0xeae5d9,0x302e29,0x80511c,0x625e54,0xe2d6bc,0x246537,0xa63431,0x245e88]),
    Theme::new("Glacier","Blanc bleuté et azur", [0xf7faff,0xeaf0f8,0xe1eaf5,0x152840,0x145595,0x465f78,0xc9dff5,0x096544,0xb52a43,0x60479b]),
    Theme::new("Rose","Porcelaine et framboise", [0xfff8fa,0xf8edf1,0xf1e3e9,0x38252f,0x982351,0x705461,0xeecfdd,0x176542,0xb32730,0x574eaa]),
]);
