package mira.game {
  import mira.Main;

  [BridgeNamespace("combat")]
  public class Combat {
    private static const CONSUMABLE_SKILL_INDEX:int = 5;

    private static function isMonsterAttackable(monster:Object):Boolean {
      if (monster == null || monster.dataLeaf == null) {
        return false;
      }

      return monster.dataLeaf.intState > 0 && monster.dataLeaf.intHP > 0;
    }

    internal static function globalCooldown(world:Object, now:Number):Number {
      var remaining:Number = world.GCD - (now - world.GCDTS);
      return remaining > 0 ? remaining : 0;
    }

    private static function cooldown(skill:Object):int {
      var world:Object = Main.Game.world;
      var now:Number = new Date().time;
      var global:Number = globalCooldown(world, now);
      if (!skill.ts) {
        return global;
      }

      var me:Object = world.myAvatar;
      var leaf:Object = me ? me.dataLeaf : null;
      var stats:Object = leaf ? leaf.sta : null;
      var haste:Number = stats ? Number(stats.$tha) || 0 : 0;
      var duration:Number = skill.OldCD != null ? skill.OldCD : skill.cd;
      var remaining:Number = Math.round(duration * (1 - Math.min(Math.max(haste, -1), 0.5))) - (now - skill.ts);
      return remaining > global ? remaining : global;
    }

    private static function potionUnavailable(world:Object, skill:Object):Boolean {
      return skill.ref == "i1" && (!skill.sArg1 || (world.lockdownPots && new Date().time - world.lockdownPotsTS <= 5000));
    }

    // Mirrors the hostility rule in the client's World.testAction.
    private static function isEnemy(world:Object, target:Object):Boolean {
      if (target == null || target.dataLeaf == null || !(target.dataLeaf.intHP > 0)) {
        return false;
      }

      var team:* = world.myAvatar.dataLeaf.pvpTeam;
      if (target.npcType == "player") {
        return world.bPvP && target.dataLeaf.pvpTeam != team;
      }

      return !world.bPvP || target.dataLeaf.react == null || target.dataLeaf.react[team] != 1;
    }

    [BridgeExport]
    public static function hasTarget():Boolean {
      if (!Player.hasAvatar()) {
        return false;
      }
      var world:Object = Main.Game.world;
      return isEnemy(world, world.myAvatar.target);
    }

    [BridgeExport]
    [BridgeTsReturnType("FlashTypes.TargetInfo | null")]
    public static function getTarget():Object {
      if (!Player.hasAvatar()) {
        return null;
      }
      var game:Object = Main.Game;
      var target:Object = game.world.myAvatar.target;
      if (target != null) {
        var dataLeaf:Object = target.dataLeaf;
        var objData:Object = target.objData;

        if (!dataLeaf || !objData) {
          return null;
        }

        if (target.npcType == "monster") {
          return {
            type: "monster",
            hp: dataLeaf.intHP,
            maxHp: dataLeaf.intHPMax,
            state: dataLeaf.intState,
            cell: dataLeaf.strFrame,
            monsterId: dataLeaf.MonID,
            monMapId: dataLeaf.MonMapID,
            level: dataLeaf.iLvl,
            race: objData.sRace,
            name: objData.strMonName,
            aggressive: objData.bRed == 1,
            auras: Auras.rows(dataLeaf)
          };
        }

        if (target.npcType == "player") {
          var player:Object = Players.row(dataLeaf);
          player.type = "player";
          return player;
        }
      }

      return null;
    }

    // actionTimeCheck clears skill.OldCD once a skill is ready, so it is called only for the auto attack, whose
    // branch returns before that.
    private static function isCoolingDown(world:Object, skill:Object):Boolean {
      return skill.auto ? !world.actionTimeCheck(skill) : cooldown(skill) > 0;
    }

    // testAction posts a chat warning when it refuses a skill that is cooling down.
    private static function tryUseSkill(game:Object, skill:Object):Boolean {
      if (!skill.isOK || skill.skillLock || isCoolingDown(game.world, skill))
        return false;

      var previousActionId:* = skill.actID;
      var previousTimestamp:* = skill.ts;
      game.world.testAction(skill);
      return skill.actID !== previousActionId || skill.ts !== previousTimestamp;
    }

    [BridgeExport]
    [BridgeTsReturnType("FlashTypes.ConsumableSkillItem | null")]
    public static function getConsumableSkillItem():Object {
      var game:Object = Main.Game;
      if (!game.world.actions || !game.world.actions.active) {
        return null;
      }

      var skill:Object = game.world.actions.active[CONSUMABLE_SKILL_INDEX];
      if (!skill || skill.ref != "i1" || skill.sArg1 == null) {
        return null;
      }

      var itemId:Number = Number(skill.sArg1);
      if (isNaN(itemId) || itemId <= 0) {
        return null;
      }

      return {
        itemId: itemId,
        // sArg1 changes before seia finishes loading the usable-item action.
        ready:
          !game.world.lockdownPots &&
          skill.isOK &&
          !skill.skillLock &&
          !skill.lock &&
          cooldown(skill) <= 0
      };
    }

    [BridgeTsParamType("selector: FlashTypes.MonsterSelector | null")]
    [BridgeExport]
    public static function useSkill(index:String, selector:Object = null, force:Boolean = false):Boolean {
      var game:Object = Main.Game;
      var skill:Object = game.world.actions.active[parseInt(index)];
      if (!skill || !World.hasCellUserData(game.world)) {
        return false;
      }

      if (selector != null) {
        var monster:Object = World.getMonster(selector);
        if (!isMonsterAttackable(monster)) {
          return false;
        }

        game.world.setTarget(monster);
        if (game.world.myAvatar.target !== monster) {
          return false;
        }
      }

      if (force || skill.tgt == "s" || skill.tgt == "f") {
        return tryUseSkill(game, skill);
      }

      if (game.world.myAvatar.target == game.world.myAvatar) {
        game.world.myAvatar.target = null;
        return false;
      }

      if (game.world.myAvatar.target != null && game.world.myAvatar.target.dataLeaf.intHP > 0) {
        game.world.approachTarget();
        return tryUseSkill(game, skill);
      }

      return false;
    }

    [BridgeExport]
    public static function getSkillCooldownRemaining(index:int):int {
      if (!Player.hasAvatar()) {
        return 0;
      }
      var game:Object = Main.Game;
      var skill:* = game.world.actions.active[index];
      if (!skill) {
        return 0;
      }

      return cooldown(skill);
    }

    private static function hasSpiritPower(leaf:Object, needed:int):Boolean {
      for each (var aura:Object in leaf.auras) {
        if (aura.nam == "Spirit Power") {
          return needed <= aura.val;
        }
      }

      return false;
    }

    private static function isDisabled(world:Object, leaf:Object):Boolean {
      for each (var aura:Object in leaf.auras) {
        var category:String = world.auraCatOf(aura);
        if (category == "stun" || category == "stone" || category == "paralyze" || category == "disable" || category == "disabled") {
          return true;
        }
      }

      return false;
    }

    // Mirrors the refusals in the client's World.testAction, except range.
    [BridgeExport]
    public static function canUseSkill(index:int):Boolean {
      return Player.hasAvatar() && skillReady(index, false);
    }

    internal static function skillReady(index:int, ignoreTarget:Boolean):Boolean {
      var world:Object = Main.Game.world;
      var skill:Object = world.actions && world.actions.active ? world.actions.active[index] : null;
      return skill != null && isCastable(world, skill, null, ignoreTarget) && !isCoolingDown(world, skill);
    }

    private static function isCastable(world:Object, skill:Object, disabled:* = null, ignoreTarget:Boolean = false):Boolean {
      var self:Object = world.myAvatar;
      var leaf:Object = self ? self.dataLeaf : null;
      if (!leaf || !skill.isOK || skill.skillLock || skill.lock || leaf.intState == 0) {
        return false;
      }

      if (potionUnavailable(world, skill)) {
        return false;
      }

      if (skill.mp != null && (!leaf.sta || Math.round(skill.mp * leaf.sta["$cmc"]) > leaf.intMP)) {
        return false;
      }

      if ((skill.sp != null && !hasSpiritPower(leaf, skill.sp)) || (disabled === null ? isDisabled(world, leaf) : disabled)) {
        return false;
      }

      if (skill.pet == null && skill.checkPet != null) {
        var pet:Object = self.getItemByEquipSlot("pe");
        if (pet == null || pet.sMeta == null || pet.sMeta.indexOf(skill.checkPet) == -1) {
          return false;
        }
      }

      if (ignoreTarget || skill.tgt == "s" || skill.tgt == "f") {
        return true;
      }

      var target:Object = self.target;
      if (!isEnemy(world, target)) {
        return false;
      }

      return !("filter" in skill && "sRace" in target.objData) || target.objData.sRace.toLowerCase() == skill.filter.toLowerCase();
    }

    [BridgeExport]
    public static function engageMonster(cell:String, monsterMapId:Number, firstAttack:Boolean, playerAuras:Boolean, targetAuras:Boolean, allies:Boolean):Object {
      if (!Player.isInGameAt(cell)) {
        return { interrupted: true };
      }

      var target:Object = Main.Game.world.myAvatar.target;
      if (firstAttack || !target || target.npcType != "monster" || !target.dataLeaf || !target.objData || Number(target.dataLeaf.MonMapID) != monsterMapId) {
        if (!attackMonster({ monsterMapId: monsterMapId })) {
          return null;
        }
      }

      return getSnapshot(playerAuras, targetAuras, allies);
    }

    [BridgeExport]
    public static function getSnapshot(playerAuras:Boolean = true, targetAuras:Boolean = true, includeAllies:Boolean = true):Object {
      var world:Object = Main.Game.world;
      var self:Object = world.myAvatar;
      if (!self || !self.dataLeaf || !world.actions || !world.actions.active) {
        return null;
      }

      var leaf:Object = self.dataLeaf;
      var disabled:Boolean = isDisabled(world, leaf);
      var skills:Array = [];
      for (var index:int = 0; index <= CONSUMABLE_SKILL_INDEX; index++) {
        var skill:Object = world.actions.active[index];
        skills.push(skill ? { cooldown: cooldown(skill), castable: isCastable(world, skill, disabled) } : null);
      }

      var target:Object = self.target;
      var targetRow:Object = null;
      if (targetAuras && target != null && target != self && target.dataLeaf != null) {
        targetRow = { auras: Auras.rows(target.dataLeaf) };
      }

      var allies:Array = null;
      if (includeAllies) {
        allies = [];
        for each (var other:Object in world.uoTree) {
          if (other && other.strUsername != leaf.strUsername && other.strFrame == leaf.strFrame && other.intHP > 0) {
            allies.push({ hp: other.intHP, maxHp: other.intHPMax });
          }
        }
      }

      return {
        hp: leaf.intHP,
        maxHp: leaf.intHPMax,
        mp: leaf.intMP,
        maxMp: leaf.intMPMax,
        auras: playerAuras ? Auras.rows(leaf) : null,
        target: targetRow,
        allies: allies,
        skills: skills
      };
    }

    [BridgeTsParamType("selector: FlashTypes.MonsterSelector")]
    [BridgeTsReturnType("FlashTypes.ConsumableCastDispatch | null")]
    [BridgeExport]
    public static function castConsumableOnMonster(selector:Object, expectedItemId:int):Object {
      // Queued requests can outlive the equipped item or target, and testAction
      // may silently decline; only a new action identity proves dispatch.
      if (!selector || expectedItemId <= 0) {
        return null;
      }

      var game:Object = Main.Game;
      var world:Object = game ? game.world : null;
      var player:Object = world ? world.myAvatar : null;
      if (
        !world ||
        !player ||
        !player.dataLeaf ||
        !world.actions ||
        !world.actions.active
      ) {
        return null;
      }

      var playerState:Number = Number(player.dataLeaf.intState);
      var playerHp:Number = Number(player.dataLeaf.intHP);
      if (
        isNaN(playerState) ||
        playerState <= 0 ||
        isNaN(playerHp) ||
        playerHp <= 0
      ) {
        return null;
      }

      var skill:Object = world.actions.active[CONSUMABLE_SKILL_INDEX];
      if (
        !skill ||
        skill.ref != "i1" ||
        skill.sArg1 == null ||
        !skill.isOK ||
        skill.skillLock ||
        skill.lock ||
        world.lockdownPots
      ) {
        return null;
      }

      var itemId:Number = Number(skill.sArg1);
      if (
        isNaN(itemId) ||
        itemId <= 0 ||
        itemId != expectedItemId ||
        cooldown(skill) > 0
      ) {
        return null;
      }

      var monster:Object = World.getMonster(selector);
      if (
        !isMonsterAttackable(monster) ||
        monster.npcType != "monster" ||
        !monster.pMC ||
        !monster.pMC.visible
      ) {
        return null;
      }

      var monsterMapId:Number = Number(monster.dataLeaf.MonMapID);
      if (isNaN(monsterMapId) || monsterMapId <= 0) {
        return null;
      }

      if (!World.hasCellUserData(world)) {
        return null;
      }

      world.setTarget(monster);
      if (world.myAvatar.target !== monster) {
        return null;
      }

      var previousActionId:* = skill.actID;
      var previousTimestamp:* = skill.ts;
      world.testAction(skill);
      if (
        !skill.lock ||
        skill.actID == null ||
        Number(skill.actID) < 0 ||
        (skill.actID === previousActionId && skill.ts === previousTimestamp)
      ) {
        return null;
      }

      return {
        actionId: Number(skill.actID),
        itemId: itemId,
        monsterMapId: monsterMapId
      };
    }

    [BridgeExport]
    public static function cancelAutoAttack():void {
      var game:Object = Main.Game;
      game.world.cancelAutoAttack();
    }

    [BridgeExport]
    public static function cancelTarget():void {
      // cancelTarget returns after stopping active auto-attack, so another call
      // is needed to clear the selected target.
      var game:Object = Main.Game;
      game.world.cancelTarget();
      game.world.cancelTarget();
    }

    [BridgeTsParamType("selector: FlashTypes.MonsterSelector")]
    [BridgeExport]
    public static function attackMonster(selector:Object):Boolean {
      if (!selector)
        return false;

      var game:Object = Main.Game;
      var monster:Object = World.getMonster(selector);
      if (isMonsterAttackable(monster) && World.hasCellUserData(game.world)) {
        game.world.setTarget(monster);
        if (game.world.myAvatar.target !== monster)
          return false;

        game.world.approachTarget();
        return true;
      }

      return false;
    }
  }
}
