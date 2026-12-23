//! Uma cena de teste isolada. O mestre controla um token pelas regras de jogador.
//! A mesa original só é lida na entrada. Nenhum evento, movimento ou exploração
//! da simulação tem acesso à conexão ou ao arquivo dela.
use super::*;

pub struct Simulation {
    table: Table,
    player: PlayerId,
    actor: TokenId,
    shown: Shown,
}

impl Table {
    pub fn simulate(&self, actor: TokenId) -> Result<Simulation> {
        let token = self.known_token(actor)?;
        let id = token.scene;
        let scene = self.scene(id)?;
        let player = self
            .owner_of(token)
            .unwrap_or_else(|| PlayerId(rand::random()));
        let (events, _) = Events::new(Arc::new(|| {}));
        let mut table = Table::new(Store::simulation()?, events, self.catalog.clone())?;
        table.system.clone_from(&self.system);
        table.templates.clone_from(&self.templates);

        let source = &self.boards;
        let copy = &mut table.boards;
        // A cena pode estar em preparo, sem ter sido mostrada aos jogadores.
        copy.active = Some(id);
        copy.scenes.insert(id, scene.clone());
        copy.life_rule = source.life_rule;
        copy.combat = source.combat.as_ref().filter(|c| c.scene == id).cloned();
        if let Some(fog) = source.fogs.get(&id) {
            copy.fogs.insert(id, fog.clone());
        }
        if let Some(known) = source.explored.get(&(id, player)) {
            copy.explored.insert((id, player), known.clone());
        }
        for wall in source.walls.values().filter(|w| w.scene == id) {
            copy.walls.insert(wall.id, wall.clone());
        }
        for light in source.lights.values().filter(|l| l.scene == id) {
            copy.lights.insert(light.id, light.clone());
        }
        for mark in source.marks.values().filter(|m| m.scene == id) {
            copy.marks.insert(mark.id, mark.clone());
        }
        for original in self.tokens_in(id) {
            let mut local = original.clone();
            if let Some(sheet) = local.sheet {
                let mut room = self
                    .sheets
                    .get(&sheet)
                    .ok_or(GmError::UnknownSheet)?
                    .clone();
                if local.id == actor {
                    room.owner = Some(player);
                }
                table.sheets.insert(sheet, room);
            }
            if local.id == actor {
                // Também permite testar NPCs ou tokens ainda na camada do mestre.
                local.hidden = false;
                local.owner = Some(player);
            }
            copy.tokens.insert(local.id, local);
        }
        Ok(Simulation {
            table,
            player,
            actor,
            shown: Shown::default(),
        })
    }
}

impl Simulation {
    /// A visão é a do dono, inclusive com visão compartilhada. Só o personagem
    /// escolhido fica sob controle do mestre durante o teste.
    pub fn updates(&mut self) -> Vec<BoardUpdate> {
        self.table.explore(self.player);
        let mut view = self.table.view(PersonId::Player(self.player));
        for token in view.tokens.values_mut() {
            token.mine = token.id == self.actor;
            token.sheet = None;
        }
        for mark in view.marks.values_mut() {
            mark.mine = false;
        }
        self.shown.update(view)
    }

    pub fn move_to(&mut self, to: Pt) -> Result<(), Reject> {
        self.table
            .move_token(PersonId::Player(self.player), self.actor, to)
    }

    pub fn use_door(&mut self, door: WallId) -> Result<(), Reject> {
        self.table.use_door(PersonId::Player(self.player), door)
    }
}
