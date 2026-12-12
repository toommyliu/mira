package mira.game {
  import flash.events.Event;
  import flash.utils.clearTimeout;
  import flash.utils.setTimeout;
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
      var game:Object = Main.Game;
      return game.world.strMapName;
    }

    [BridgeExport]
    public static function jump(cell:String, pad:String = "Spawn"):void {
      if (!cell)
        return;

      var game:Object = Main.Game;
      game.world.moveToCell(cell, pad);
    }

    private static var cancelArrival:Function;

    internal static function moveToCell(cell:String, pad:String, correct:Boolean, clientOnly:Boolean):void {
      if (cancelArrival != null) {
        cancelArrival();
      }

      var world:Object = Main.Game.world;
      world.moveToCell(cell, pad, clientOnly);
      var map:Object = world.map;
      if (!correct || !map || !map.stage || pad.toLowerCase() == "none") {
        return;
      }

      // The map passes through Blank. Its pads are placed together when the destination is constructed.
      var pending:uint;
      var expiry:uint = setTimeout(cancel, 2000);
      function cancel():void {
        map.removeEventListener(Event.ADDED, schedule);
        clearTimeout(expiry);
        clearTimeout(pending);
        cancelArrival = null;
      }
      function schedule(event:Event = null):void {
        if (!pending) {
          pending = setTimeout(check, 50);
        }
      }
      function check():void {
        pending = 0;
        if (world.map !== map || world.strFrame != cell || world.strPad != pad || !map.stage) {
          cancel();
          return;
        }
        if (map.isPlaying || map.currentLabel != cell || !world.bitWalk) {
          return;
        }

        cancel();
        if (!map[pad]) {
          var fallback:String = correctedPad(pad);
          if (fallback) {
            world.moveToCell(cell, fallback, clientOnly);
          }
        }
      }
      cancelArrival = cancel;
      map.addEventListener(Event.ADDED, schedule);
      schedule();
    }

    private static function correctedPad(requested:String):String {
      var pads:Object = {};
      for each (var name:String in World.getCellPads()) {
        pads[name.toLowerCase()] = name;
      }
      return pads[requested.toLowerCase()] || pads.left || pads.spawn || pads.center ||
        pads.right || pads.top || pads.bottom || pads.up || pads.down;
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
      return [game.world.myAvatar.pMC.x, game.world.myAvatar.pMC.y];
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
    public static function rest():void {
      var game:Object = Main.Game;
      game.world.rest();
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
      game.world['goto'](name);
    }
  }
}
