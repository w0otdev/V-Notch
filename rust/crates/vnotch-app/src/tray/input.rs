use vnotch_core::clipboard::EntryId;

#[derive(Clone, Debug, PartialEq, Eq, Hash, Default)]
pub enum Hit {
    #[default]
    Background,
    Backdrop,
    Category(String),
    Card(EntryId),
    Reveal(EntryId),
    CardCopy(EntryId),
    CardPin(EntryId),
    CardMenu(EntryId),
    Search,
    Clear,
    SelectAll,
    Empty,
    Delete,
    Add,
    Accept,
    Cancel,
    Copy,
    Pin,
    Details,
    DetailsCopy,
    DetailsReveal,
    Groups,
    MovePersonal,
    Archive,
    Assign(String),
    PinBack,
    ForgotPin,
    LabelField,
    ResetField,
}

impl Hit {
    pub fn card_id(&self) -> Option<EntryId> {
        match self {
            Self::Card(id)
            | Self::Reveal(id)
            | Self::CardCopy(id)
            | Self::CardPin(id)
            | Self::CardMenu(id) => Some(*id),
            _ => None,
        }
    }

    pub fn is_menu_action(&self) -> bool {
        matches!(
            self,
            Self::Copy
                | Self::Pin
                | Self::Details
                | Self::Groups
                | Self::MovePersonal
                | Self::Archive
                | Self::Delete
                | Self::Reveal(_)
                | Self::Assign(_)
        )
    }
}
