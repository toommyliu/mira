package mira.game {
  import mira.Main;

  [BridgeNamespace("player")]
  public class Player {

    [BridgeExport]
    public static function joinMap(map:String, cell:String = "Enter", pad:String = "Spawn"):void {
      if (!map)
        return;

      var game:Object = Main.Game;
      game.world.gotoTown(map, cell, pad);
    }

    [BridgeExport]
    public static function getMap():String {
      return hasAvatar() ? Main.Game.world.strMapName : null;
    }

    [BridgeExport]
    public static function jumpLocal(cell:String, pad:String):void {
      Main.Game.world.moveToCell(cell, pad, true);
    }

    [BridgeExport]
    public static function jump(cell:String, pad:String = "Spawn"):void {
      if (!cell)
        return;

      var game:Object = Main.Game;
      game.world.moveToCell(cell, pad);
    }

    [BridgeExport]
    public static function getCell():String {
      return hasAvatar() ? Main.Game.world.strFrame : null;
    }

    [BridgeExport]
    public static function getPad():String {
      return hasAvatar() ? Main.Game.world.strPad : null;
    }

    [BridgeExport]
    public static function getFactions():Array {
      var me:Object = avatar();
      return me ? me.factions : null;
    }

    [BridgeExport]
    public static function getFaction(query:Object):Object {
      var factions:Array = getFactions();
      if (!factions || !query) {
        return null;
      }

      var byName:Boolean = query is String;
      for each (var faction:Object in factions) {
        if (!faction || !(faction.sName is String)) {
          continue;
        }
        if (byName ? Names.matches(faction.sName, String(query)) : Number(faction.FactionID) === query) {
          return faction;
        }
      }
      return null;
    }

    [BridgeExport]
    public static function getFactionRank(query:Object):int {
      var faction:Object = getFaction(query);
      return faction ? faction.iRank : 0;
    }

    [BridgeExport]
    public static function getFactionRep(query:Object):int {
      var faction:Object = getFaction(query);
      return faction ? faction.iRep : 0;
    }

    internal static function avatar():Object {
      var game:Object = Main.Game;
      var me:Object = Auth.isLoggedIn() && game.world ? game.world.myAvatar : null;
      return me && me.dataLeaf != null && me.objData != null ? me : null;
    }

    [BridgeExport]
    public static function hasAvatar():Boolean {
      return avatar() != null;
    }

    [BridgeExport]
    public static function isAlive():Boolean {
      var me:Object = avatar();
      return me != null && int(me.dataLeaf.intHP) > 0 && int(me.dataLeaf.intState) != 0;
    }

    [BridgeExport]
    public static function getAvatarState():* {
      var me:Object = avatar();
      return me ? int(me.dataLeaf.intState) : null;
    }

    [BridgeExport]
    public static function getHp():int {
      var me:Object = avatar();
      return me ? me.dataLeaf.intHP : 0;
    }

    [BridgeExport]
    public static function getMaxHp():int {
      var me:Object = avatar();
      return me ? me.dataLeaf.intHPMax : 0;
    }

    [BridgeExport]
    public static function getMp():int {
      var me:Object = avatar();
      return me ? me.dataLeaf.intMP : 0;
    }

    [BridgeExport]
    public static function getMaxMp():int {
      var me:Object = avatar();
      return me ? me.dataLeaf.intMPMax : 0;
    }

    [BridgeExport]
    public static function getLevel():int {
      var me:Object = avatar();
      return me ? me.dataLeaf.intLevel : 0;
    }

    [BridgeExport]
    public static function getGold():int {
      var me:Object = avatar();
      return me ? me.objData.intGold : 0;
    }

    [BridgeExport]
    public static function getAcs():int {
      var me:Object = avatar();
      return me ? me.objData.intCoins : 0;
    }

    [BridgeExport]
    public static function isMember():Boolean {
      var me:Object = avatar();
      return me ? me.isUpgraded() : false;
    }

    [BridgeExport]
    public static function isAfk():Boolean {
      var me:Object = avatar();
      return me ? me.dataLeaf.afk : false;
    }

    [BridgeExport]
    public static function getPosition():Array {
      var me:Object = avatar();
      var mc:Object = me ? me.pMC : null;
      return mc ? [mc.x, mc.y] : null;
    }

    [BridgeExport]
    public static function walkTo(x:int, y:int, walkSpeed:Number = NaN):Boolean {
      var game:Object = Main.Game;
      if (isNaN(walkSpeed) || walkSpeed <= 0)
        walkSpeed = game.world.WALKSPEED;

      walk(x, y, walkSpeed);
      return true;
    }

    internal static function walk(x:int, y:int, speed:Number):void {
      var world:Object = Main.Game.world;
      var movie:Object = world.myAvatar.pMC;
      movie.walkTo(x, y, speed);
      world.moveRequest({mc: movie, tx: x, ty: y, sp: speed});
    }

    [BridgeExport]
    public static function isFullyRested():* {
      var me:Object = avatar();
      if (!me) {
        return null;
      }
      var leaf:Object = me.dataLeaf;
      var maxHp:int = leaf.intHPMax;
      return maxHp > 0 && int(leaf.intHP) >= maxHp && int(leaf.intMP) >= int(leaf.intMPMax);
    }

    [BridgeExport]
    public static function rest():Boolean {
      var me:Object = avatar();
      if (!me || me.dataLeaf.intState != 1) {
        return false;
      }
      Main.Game.world.rest();
      return true;
    }

    [BridgeExport]
    public static function hasActiveBoost(boostType:String):Boolean {
      var me:Object = avatar();
      if (!me || !boostType)
        return false;

      if (boostType.indexOf("gold") > -1) {
        return me.objData.iBoostG > 0;
      }

      if (boostType.indexOf("xp") > -1) {
        return me.objData.iBoostXP > 0;
      }

      if (boostType.indexOf("rep") > -1) {
        return me.objData.iBoostRep > 0;
      }

      if (boostType.indexOf("class") > -1) {
        return me.objData.iBoostCP > 0;
      }

      return false;
    }

    [BridgeExport]
    public static function getAuras():Array {
      var me:Object = avatar();
      return Auras.rows(me ? me.dataLeaf : null);
    }

    [BridgeExport]
    public static function getClassName():String {
      var me:Object = avatar();
      return me ? me.objData.strClassName.toUpperCase() : null;
    }

    [BridgeExport]
    public static function getUserId():int {
      var me:Object = avatar();
      return me ? me.uid : 0;
    }

    [BridgeExport]
    public static function getCharId():int {
      var me:Object = avatar();
      return me ? me.objData.CharID : 0;
    }

    [BridgeExport]
    public static function getGender():String {
      var game:Object = Main.Game;
      return game.world.myAvatar.objData.strGender.toUpperCase();
    }

    [BridgeExport]
    public static function getData():Object {
      var me:Object = Main.Game.world.myAvatar;
      if (!me || !me.objData) {
        return null;
      }

      var identity:Object = {};
      addIdentity(identity, me.objData);
      return identity;
    }

    internal static function addIdentity(row:Object, data:Object):void {
      row.strUsername = data.strUsername;
      row.guild = data.guild ? {Name: data.guild.Name} : null;
      row.intLevel = data.intLevel;
      row.strClassName = data.strClassName;
    }

    [BridgeExport]
    public static function getReadiness():int {
      if (!Auth.isLoggedIn()) {
        return 0;
      }
      if (!World.isLoaded()) {
        return 1;
      }

      var avatar:Object = Main.Game.world.myAvatar;
      if (!avatar) {
        return 2;
      }

      var items:Array = avatar.items as Array;
      var playerMovie:Object = avatar.pMC;
      return Boolean(items) && items.length > 0 && Boolean(playerMovie) && playerMovie.artLoaded() ? 3 : 2;
    }

    [BridgeExport]
    public static function isInGameAt(cell:String = null):Boolean {
      return Auth.isLoggedIn() && World.isLoaded() && Main.Game.world.strFrame == cell;
    }

    [BridgeExport]
    public static function goToPlayer(name:String):String {
      if (!name) {
        return null;
      }

      var game:Object = Main.Game;
      var key:String = name.toLowerCase();
      var target:Object = game.world.uoTree[key];
      // The game handles a nearby player locally, without a moveToArea reply.
      var cell:String = target && key != game.sfc.myUserName.toLowerCase() ? target.strFrame : null;
      game.world['goto'](name);
      return cell;
    }
  }
}
