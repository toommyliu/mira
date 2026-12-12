package mira.game {
  import flash.display.DisplayObject;
  import flash.utils.clearInterval;
  import flash.utils.getQualifiedClassName;
  import flash.utils.setInterval;
  import mira.Main;

  [BridgeNamespace("player")]
  public class Player {

    [BridgeExport]
    public static function joinMap(map:String, cell:String = "Enter", pad:String = "Spawn"):void {
      if (!map)
        return;

      var game:Object = Main.Game;
      cancelArrival();
      game.world.gotoTown(map, cell, pad);
    }

    [BridgeExport]
    public static function getMap():String {
      var game:Object = Main.Game;
      return game.world.strMapName;
    }

    [BridgeExport]
    public static function jump(cell:String, pad:String = "Spawn"):void {
      if (!cell)
        return;

      var game:Object = Main.Game;
      cancelArrival();
      game.world.moveToCell(cell, pad);
    }

    private static const PAD_CLASS:RegExp = /(?:^|::)Pad_\d+$/;
    private static var arrival:uint;

    private static function cancelArrival():void {
      if (arrival) {
        clearInterval(arrival);
        arrival = 0;
      }
    }

    internal static function moveToCell(cell:String, pad:String, correct:Boolean, clientOnly:Boolean):void {
      cancelArrival();
      var world:Object = Main.Game.world;
      var map:Object = world.map;
      var mapName:String = world.strMapName;
      world.moveToCell(cell, pad, clientOnly);
      if (!correct || !map || !map.stage || pad.toLowerCase() == "none") {
        return;
      }

      // The timeline, bitWalk and pad bindings can settle after the last display-list event.
      var attempts:int = 40;
      arrival = setInterval(function():void {
        if (!Main.Game || Main.Game.world !== world || world.map !== map || world.strMapName != mapName ||
            !map.stage || world.mapLoadInProgress || world.strFrame != cell || world.strPad != pad) {
          cancelArrival();
          return;
        }
        var movie:Object = world.myAvatar ? world.myAvatar.pMC : null;
        if (movie && (movie.walking || movie.steering)) {
          cancelArrival();
          return;
        }
        if (world.bitWalk && !map.isPlaying && map.currentLabel == cell) {
          var requested:Object = pad in map ? map[pad] : null;
          var destination:String = requested ? pad : fallbackPad(map);
          if (destination) {
            cancelArrival();
            if (!requested || !atPad(movie, requested)) {
              world.moveToCell(cell, destination, clientOnly);
            }
            return;
          }
        }
        if (--attempts == 0) {
          cancelArrival();
        }
      }, 50);
    }

    private static function atPad(movie:Object, pad:Object):Boolean {
      // updateUserDisplay adds a random offset of -5 to +4 pixels per axis.
      return movie && movie.x >= int(pad.x - 5) && movie.x <= int(pad.x + 4) &&
        movie.y >= int(pad.y - 5) && movie.y <= int(pad.y + 4);
    }

    private static function fallbackPad(map:Object):String {
      var first:String;
      var count:int = map.numChildren;
      for (var i:int = 0; i < count; i++) {
        var child:DisplayObject = map.getChildAt(i);
        var name:String = child.name;
        if (!name || !(name in map) || map[name] !== child || !PAD_CLASS.test(getQualifiedClassName(child))) {
          continue;
        }
        if (name == "Left") {
          return name;
        }
        if (!first) {
          first = name;
        }
      }
      return first;
    }

    [BridgeExport]
    public static function getCell():String {
      var game:Object = Main.Game;
      return game.world.strFrame;
    }

    [BridgeExport]
    public static function getPad():String {
      var game:Object = Main.Game;
      return game.world.strPad;
    }

    [BridgeExport]
    public static function getFactions():Array {
      return hasAvatar() ? Main.Game.world.myAvatar.factions : null;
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
        if (byName ? faction.sName.toLowerCase() === query : Number(faction.FactionID) === query) {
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

    [BridgeExport]
    public static function hasAvatar():Boolean {
      var game:Object = Main.Game;
      var avatar:Object = game && game.world ? game.world.myAvatar : null;
      return Auth.isLoggedIn() && avatar != null && avatar.dataLeaf != null && avatar.objData != null;
    }

    [BridgeExport]
    public static function getState():int {
      var game:Object = Main.Game;
      return game.world.myAvatar.dataLeaf.intState;
    }

    [BridgeExport]
    public static function getHp():int {
      var game:Object = Main.Game;
      return game.world.myAvatar.dataLeaf.intHP;
    }

    [BridgeExport]
    public static function getMaxHp():int {
      var game:Object = Main.Game;
      return game.world.myAvatar.dataLeaf.intHPMax;
    }

    [BridgeExport]
    public static function getMp():int {
      var game:Object = Main.Game;
      return game.world.myAvatar.dataLeaf.intMP;
    }

    [BridgeExport]
    public static function getMaxMp():int {
      var game:Object = Main.Game;
      return game.world.myAvatar.dataLeaf.intMPMax;
    }

    [BridgeExport]
    public static function getLevel():int {
      var game:Object = Main.Game;
      return game.world.myAvatar.dataLeaf.intLevel;
    }

    [BridgeExport]
    public static function getGold():int {
      var game:Object = Main.Game;
      return game.world.myAvatar.objData.intGold;
    }

    [BridgeExport]
    public static function getAcs():int {
      var game:Object = Main.Game;
      return game.world.myAvatar.objData.intCoins;
    }

    [BridgeExport]
    public static function isMember():Boolean {
      var game:Object = Main.Game;
      return game.world.myAvatar.isUpgraded();
    }

    [BridgeExport]
    public static function isAfk():Boolean {
      var game:Object = Main.Game;
      return game.world.myAvatar.dataLeaf.afk;
    }

    [BridgeExport]
    public static function getPosition():Array {
      var game:Object = Main.Game;
      var avatar:Object = game && game.world ? game.world.myAvatar : null;
      var mc:Object = avatar ? avatar.pMC : null;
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
      cancelArrival();
      movie.walkTo(x, y, speed);
      world.moveRequest({mc: movie, tx: x, ty: y, sp: speed});
    }

    [BridgeExport]
    public static function rest():Boolean {
      var world:Object = Main.Game.world;
      var avatar:Object = world ? world.myAvatar : null;
      if (!avatar || !avatar.dataLeaf || avatar.dataLeaf.intState != 1) {
        return false;
      }
      world.rest();
      return true;
    }

    [BridgeExport]
    public static function hasActiveBoost(boostType:String):Boolean {
      if (!boostType)
        return false;

      var game:Object = Main.Game;
      if (boostType.indexOf("gold") > -1) {
        return game.world.myAvatar.objData.iBoostG > 0;
      }

      if (boostType.indexOf("xp") > -1) {
        return game.world.myAvatar.objData.iBoostXP > 0;
      }

      if (boostType.indexOf("rep") > -1) {
        return game.world.myAvatar.objData.iBoostRep > 0;
      }

      if (boostType.indexOf("class") > -1) {
        return game.world.myAvatar.objData.iBoostCP > 0;
      }

      return false;
    }

    [BridgeExport]
    public static function getAuras():Array {
      return Auras.rows(Main.Game.world.myAvatar.dataLeaf);
    }

    [BridgeExport]
    public static function getClassName():String {
      var game:Object = Main.Game;
      return game.world.myAvatar.objData.strClassName.toUpperCase();
    }

    [BridgeExport]
    public static function getUserId():int {
      var game:Object = Main.Game;
      return game.world.myAvatar.uid;
    }

    [BridgeExport]
    public static function getCharId():int {
      var game:Object = Main.Game;
      return game.world.myAvatar.objData.CharID;
    }

    [BridgeExport]
    public static function getGender():String {
      var game:Object = Main.Game;
      return game.world.myAvatar.objData.strGender.toUpperCase();
    }

    [BridgeExport]
    public static function getData():Object {
      var game:Object = Main.Game;
      if (!game.world.myAvatar) {
        return null;
      }

      return game.world.myAvatar.objData;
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
    public static function goToPlayer(name:String):void {
      if (!name) {
        return;
      }

      var game:Object = Main.Game;
      cancelArrival();
      game.world['goto'](name);
    }
  }
}
