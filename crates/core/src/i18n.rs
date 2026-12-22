use std::sync::atomic::{AtomicBool, Ordering};

/// Language of the messages for the user. English is the development language.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Language {
    English,
    Spanish,
}

impl Language {
    /// The language of a system locale such as `es-ES`, `es_MX.UTF-8` or `en-US`.
    pub fn from_locale(locale: &str) -> Self {
        let language = locale.split(['-', '_', '.', '@']).next().unwrap_or_default();
        if language.eq_ignore_ascii_case("es") { Self::Spanish } else { Self::English }
    }
}

static SPANISH: AtomicBool = AtomicBool::new(false);

pub fn set_language(language: Language) {
    SPANISH.store(language == Language::Spanish, Ordering::Relaxed);
}

pub fn language() -> Language {
    if SPANISH.load(Ordering::Relaxed) { Language::Spanish } else { Language::English }
}

/// `english` in the current language, with each `{}` replaced by the next argument.
pub(crate) fn localized(english: &str, arguments: &[&str]) -> String {
    translate(english, language(), arguments)
}

pub(crate) fn translate(english: &str, language: Language, arguments: &[&str]) -> String {
    let template = match language {
        Language::English => english,
        Language::Spanish => TRANSLATIONS.iter().find(|(key, _)| *key == english).map_or(english, |(_, text)| text),
    };
    let mut pieces = template.split("{}");
    let mut text = pieces.next().unwrap_or_default().to_owned();
    for (index, piece) in pieces.enumerate() {
        text.push_str(arguments.get(index).copied().unwrap_or("{}"));
        text.push_str(piece);
    }
    text
}

pub(crate) const TRANSLATIONS: &[(&str, &str)] = &[
    (
        "The server rejected the push. The branch may be protected.",
        "El servidor rechazó el push. Puede que la rama esté protegida.",
    ),
    (
        "The remote has changes you don't have. Pull before pushing.",
        "El remoto tiene cambios que no tienes. Haz pull antes de subir.",
    ),
    (
        "Could not authenticate with the remote. Check your SSH key or credentials.",
        "No se pudo autenticar con el remoto. Revisa tu clave SSH o tus credenciales.",
    ),
    ("Could not connect to the remote.", "No se pudo conectar con el remoto."),
    (
        "The remote repository was not found, or you don't have access to it.",
        "No se encontró el repositorio remoto o no tienes acceso a él.",
    ),
    (
        "You have local changes that would be lost. Commit or discard them first.",
        "Tienes cambios locales que se perderían. Haz commit o descártalos primero.",
    ),
    ("Your branch and the remote one have diverged.", "Tu rama y la remota han divergido."),
    ("There are conflicts to resolve.", "Hay conflictos que resolver."),
    ("There are no staged changes to commit.", "No hay cambios preparados para el commit."),
    (
        "A git hook rejected the operation. Check the details.",
        "Un hook de git rechazó la operación. Revisa los detalles.",
    ),
    (
        "git produced no output for {} minutes and was stopped. A slow hook or the network may be the cause.",
        "git no mostró nada durante {} minutos y se detuvo. Puede deberse a un hook lento o a la red.",
    ),
    (
        "git produced no output for {} seconds and was stopped. A slow hook or the network may be the cause.",
        "git no mostró nada durante {} segundos y se detuvo. Puede deberse a un hook lento o a la red.",
    ),
    ("git took too long and was stopped.", "git tardó demasiado y se detuvo."),
    ("The operation was cancelled.", "La operación se canceló."),
    ("Needs your permission.", "Necesita tu permiso."),
    (
        "Not committed: another program has changed the files or the branch. Check them and try again.",
        "No se ha hecho el commit: otro programa ha cambiado los archivos o la rama. Revísalos y vuelve a intentarlo.",
    ),
    (
        "Not restored, to keep what is in their place now: {}",
        "No se han restaurado, para conservar lo que hay ahora en su lugar: {}",
    ),
    (
        "A merge, rebase or similar operation is in progress. Finish or abort it first.",
        "Hay un merge, un rebase u otra operación a medias. Termínala o abórtala primero.",
    ),
    ("git {} failed (code {}).", "git {} falló (código {})."),
    ("Detached HEAD: there is no branch to push.", "HEAD desacoplado: no hay rama que subir."),
    ("Not pushed: the current branch is no longer {}.", "No se ha subido nada: la rama actual ya no es {}."),
    ("There is no operation in progress.", "No hay ninguna operación en curso."),
    ("Not deleted because they are nested repositories: {}", "No se han borrado porque son repositorios anidados: {}"),
    ("That restore point does not exist any more.", "Ese punto de restauración ya no existe."),
    (
        "The worktree was deleted, but the branch {} stays: it has commits that are not merged.",
        "El worktree se ha borrado, pero la rama {} se queda: tiene commits sin fusionar.",
    ),
    ("Not deleted: the worktree is locked. {}", "No se ha borrado: el worktree está bloqueado. {}"),
    (
        "Not deleted: the worktree has changed. Check it and try again.",
        "No se ha borrado: el worktree ha cambiado. Revísalo y vuelve a intentarlo.",
    ),
    (
        "Not deleted because of its nested repositories: {}",
        "No se ha borrado porque contiene repositorios anidados: {}",
    ),
    ("Not deleted because of its submodules: {}", "No se ha borrado porque contiene submódulos: {}"),
    (
        "Not deleted: {} has changes that git was told to ignore (skip-worktree or assume-unchanged).",
        "No se ha borrado: {} tiene cambios que git tiene orden de ignorar (skip-worktree o assume-unchanged).",
    ),
    (
        "Not deleted: it has commits that are in no branch. Create a branch there first.",
        "No se ha borrado: tiene commits que no están en ninguna rama. Crea antes una rama en él.",
    ),
    (
        "Nothing was done: git cannot save {}. Rename it or move it and try again.",
        "No se ha hecho nada: git no puede guardar {}. Cámbiale el nombre o muévelo e inténtalo otra vez.",
    ),
    (
        "Nothing was done: the file has changed. Check it and try again.",
        "No se ha hecho nada: el archivo ha cambiado. Revísalo y vuelve a intentarlo.",
    ),
];
