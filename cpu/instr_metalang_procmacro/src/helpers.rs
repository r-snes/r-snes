use proc_macro2::{Ident, Literal, TokenStream, TokenTree};
use quote::{ToTokens, TokenStreamExt, quote};

use crate::helpers::ModulePathError::{InvalidToken, UnexpectedEndOfStream};

#[derive(Default, Clone)]
pub struct ModulePath {
    pub absolute: bool,
    pub segments: Vec<Ident>,
}

impl std::fmt::Display for ModulePath {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut it = self.segments.iter();
        let Some(first) = it.next() else {
            return Ok(());
        };
        if self.absolute {
            write!(f, "::{first}")?;
        } else {
            write!(f, "{first}")?;
        }
        for path_segment in it {
            write!(f, "::{path_segment}")?;
        }
        Ok(())
    }
}

#[derive(Copy, Clone, Debug)]
pub enum ModulePathError {
    InvalidToken,
    UnexpectedEndOfStream,
}
impl ModulePathError {
    pub fn desc(self) -> &'static str {
        match self {
            Self::InvalidToken => "invalid token in module path",
            Self::UnexpectedEndOfStream => "unexpected end of stream of module path",
        }
    }
}

impl ModulePath {
    pub fn to_str_literal(&self) -> Literal {
        Literal::string(&self.to_string())
    }

    pub fn from_tokens(
        it: &mut impl Iterator<Item = TokenTree>,
    ) -> Result<(Self, Option<TokenTree>), ModulePathError> {
        let get_ident = |x| match x {
            None => Err(UnexpectedEndOfStream),
            Some(TokenTree::Ident(id)) => Ok(id),
            _ => Err(InvalidToken),
        };
        let get_colon = |x| match x {
            None => Err(UnexpectedEndOfStream),
            Some(TokenTree::Punct(p)) if p.as_char() == ':' => Ok(()),
            _ => Err(InvalidToken),
        };

        let absolute;
        let mut segments = vec![];
        match it.next() {
            None => return Err(UnexpectedEndOfStream),
            tt @ Some(TokenTree::Punct(_)) => {
                get_colon(tt)?;
                get_colon(it.next())?;
                absolute = true;
                segments.push(get_ident(it.next())?);
            }
            tt => {
                segments.push(get_ident(tt)?);
                absolute = false;
            }
        }

        let last = loop {
            match it.next() {
                Some(TokenTree::Punct(p)) if p.as_char() == ':' => (),
                tt => break tt,
            }
            get_colon(it.next())?;
            segments.push(get_ident(it.next())?);
        };

        Ok((Self { segments, absolute }, last))
    }
}

impl ToTokens for ModulePath {
    fn to_tokens(&self, tokens: &mut TokenStream) {
        tokens.append_separated(self.segments.iter(), quote!(::));
    }
}
