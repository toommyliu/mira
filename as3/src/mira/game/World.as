package mira.game
{
import mira.Main;
import flash.display.DisplayObject;

[BridgeNamespace("world")]
public class World
  {
    private static var padNames:RegExp = /^(Spawn|Center|Left|Right|Up|Down|Top|Bottom)$/i;

    private static function getStringSelector(selector:Object, key:String):String
    {
      var value:* = selector[key];
      if (!(value is String))
      {
        return null;
      }

      return String(value);
    }

    private static function getNumberSelector(selector:Object, key:String):Number
    {
      var value:* = selector[key];
      if (!(value is Number) && !(value is int) && !(value is uint))
      {
        return NaN;
      }

      return Number(value);
    }

    private static function sameText(left:*, right:*):Boolean
    {
      return left != null && right != null && String(left).toLowerCase() == String(right).toLowerCase();
    }

    [BridgeIgnore]
    public static function isLoaded():Boolean
    {
      var game:Object = Main.Game;
      var world:Object = game ? game.world : null;
      if (!world || world.mapLoadInProgress || !world.map)
      {
        return false;
      }

      try
      {
        var scene:Object = world.map.currentScene;
        if (!scene || !scene.labels)
        {
          return false;
        }

        return game.numChildren > 0 && game.getChildAt((game.numChildren - 1)) != game.mcConnDetail;
      }
      catch (e:Error)
      {
        return false;
      }

      return false;
    }

    // Players in the cell exist before their retrieveUserDatas reply sets objData, and the
    // game's testAction reads objData from every player in the cell.
    [BridgeIgnore]
    public static function hasCellUserData(world:Object):Boolean
    {
      var frame:String = world.myAvatar.dataLeaf.strFrame;
      for each (var avatar:Object in world.avatars)
      {
        if (avatar.dataLeaf != null && avatar.dataLeaf.strFrame == frame && avatar.objData == null)
        {
          return false;
        }
      }

      return true;
    }

    private static function location():Object
    {
      var readiness:int = Player.getReadiness();
      if (readiness < 3)
      {
        return readiness == 0 ? null : {};
      }

      var world:Object = Main.Game.world;
      var map:String = world.strMapName;
      return {
        map: map,
        area: world.strAreaName,
        house: sameText(map, "house") && world.objHouseData ? world.objHouseData.unm : null,
        cell: world.strFrame,
        pad: world.strPad,
        label: world.mapEntered && !world.map.isPlaying ? world.map.currentLabel : null
      };
    }

    [BridgeExport]
    public static function hasPad(pad:String):Boolean
    {
      return Main.resolvePath(Main.Game.world, ["map", pad], true) != null;
    }

    [BridgeExport]
    public static function takeReturnInfo():Object
    {
      var world:Object = Main.Game.world;
      var saved:Object = world.returnInfo;
      world.returnInfo = null;
      return saved;
    }

    [BridgeExport]
    public static function restoreReturnInfo(saved:Object):void
    {
      Main.Game.world.returnInfo = saved;
    }

    [BridgeExport]
    public static function getAreaId():Number
    {
      var id:* = Player.hasAvatar() ? Main.Game.world.curRoom : null;
      return id is Number && isFinite(id) ? id : 0;
    }

    [BridgeExport]
    public static function getAreaName():String
    {
      return Player.hasAvatar() ? Main.Game.world.strAreaName as String : null;
    }

    [BridgeExport]
    public static function getLocation():Object
    {
      var at:Object = location();
      if (at && at.map != null)
      {
        var data:Object = Main.Game.world.myAvatar.objData;
        if (data)
        {
          Player.addIdentity(at, data);
        }
      }
      return at;
    }

    [BridgeExport]
    public static function getJumpChoices(includeCells:Boolean):Object
    {
      var at:Object = location();
      if (at && sameText(at.label, at.cell))
      {
        if (includeCells)
        {
          at.cells = getCells();
        }
        at.pads = getCellPads();
      }
      return at;
    }

    [BridgeExport]
    public static function isCellReady(cell:String, pad:String = null):Boolean
    {
      var game:Object = Main.Game;
      var world:Object = game ? game.world : null;
      if (
        !world ||
        !cell ||
        world.mapLoadInProgress ||
        !world.mapEntered ||
        !world.map ||
        !world.myAvatar ||
        !world.myAvatar.pMC ||
        !world.CHARS
      )
      {
        return false;
      }

      try
      {
        return (
          sameText(world.strFrame, cell) &&
          (pad == null || sameText(world.strPad, pad)) &&
          Boolean(world.map.stage) &&
          !world.map.isPlaying &&
          Boolean(world.bitWalk) &&
          Boolean(world.myAvatar.pMC.stage) &&
          world.CHARS.contains(world.myAvatar.pMC) &&
          hasCellUserData(world)
        );
      }
      catch (e:Error)
      {
        return false;
      }

      return false;
    }


    [BridgeExport]
    [BridgeRustType("gameAction: GameAction")]
    public static function isActionAvailable(gameAction:String):Boolean
    {
      var game:Object = Main.Game;
      var world:Object = game ? game.world : null;
      var lock:Object = world && world.lock ? world.lock[gameAction] : null;
      return lock != null && new Date().getTime() - lock.ts >= lock.cd;
    }

    [BridgeExport]
    public static function isMonsterAvailable(monsterMapId:Number):Boolean
    {
      var game:Object = Main.Game;
      var monster:Object = game.world.getMonster(monsterMapId);
      if (!monster)
      {
        return false;
      }

      return Boolean(monster.pMC) && monster.dataLeaf.intState > 0;
    }

    [BridgeExport]
    public static function getAvailableMonsterMapIds(firstOnly:Boolean):Array
    {
      var world:Object = Main.Game.world;
      var cell:String = world.strFrame;
      var ids:Array = [];

      for each (var mon:Object in world.monsters)
      {
        if (!mon || !mon.dataLeaf || mon.dataLeaf.strFrame != cell)
        {
          continue;
        }

        var monsterMapId:Number = Number(mon.dataLeaf.MonMapID);
        if (monsterMapId == int(monsterMapId) && isMonsterAvailable(monsterMapId))
        {
          ids.push(monsterMapId);
          if (firstOnly)
          {
            break;
          }
        }
      }

      return ids;
    }

    [BridgeIgnore]
    public static function monsterRow(mon:Object):Object
    {
      var leaf:Object = mon.dataLeaf;
      var data:Object = mon.objData;
      return {
        monMapId: Number(leaf.MonMapID),
        monsterId: Number(data.MonID),
        name: String(data.strMonName || ""),
        race: String(data.sRace || ""),
        cell: String(leaf.strFrame || ""),
        hp: Number(leaf.intHP),
        maxHp: Number(leaf.intHPMax),
        level: Number(leaf.iLvl || data.iLvl),
        state: int(leaf.intState),
        available: Boolean(mon.pMC) && leaf.intState > 0,
        aggressive: data.bRed == 1,
        auras: Auras.rows(leaf)
      };
    }

    [BridgeExport]
    public static function findMonster(selector:Object, here:Boolean):Object
    {
      if (!Player.hasAvatar() || !Main.Game.world.monsters || !selector)
      {
        return null;
      }
      var world:Object = Main.Game.world;
      var cell:String = String(world.strFrame || "").toLowerCase();
      var name:String = getStringSelector(selector, "name");
      var wanted:Number = getNumberSelector(selector, "monsterMapId");
      var first:Object = null;
      for each (var mon:Object in world.monsters)
      {
        if (!mon || !mon.objData || !mon.dataLeaf)
        {
          continue;
        }
        var id:Number = Number(mon.dataLeaf.MonMapID);
        if (!(id > 0) || id != int(id) || (name == null && id != wanted))
        {
          continue;
        }
        var local:Boolean = String(mon.dataLeaf.strFrame || "").toLowerCase() == cell;
        if (!local && (here || first))
        {
          continue;
        }
        if (name != null && name != "*" && !Names.matches(mon.objData.strMonName, name))
        {
          continue;
        }
        if (local)
        {
          return monsterRow(mon);
        }
        first = mon;
      }
      return first ? monsterRow(first) : null;
    }

    [BridgeExport]
    public static function getMonsters(cell:String = null, query:Object = null, firstHere:String = null):Array
    {
      var game:Object = Main.Game;
      var monsters:Array = [];
      var wanted:String = cell == null ? null : cell.toLowerCase();
      var byId:Boolean = query is Number;
      var name:String = query === "*" ? null : query as String;
      if (!Player.hasAvatar() || !game.world.monsters)
      {
        return monsters;
      }

      for each (var mon:Object in game.world.monsters)
      {
        if (!mon || !mon.objData || !mon.dataLeaf
            || (byId && Number(mon.dataLeaf.MonMapID) !== query)
            || (wanted != null && !Names.matches(mon.dataLeaf.strFrame, wanted)))
        {
          continue;
        }

        if (name != null)
        {
          var stored:* = mon.objData.strMonName;
          if (Names.NON_ASCII.test(stored))
          {
            // Rust decides whether this name matches, so keep scanning.
            firstHere = null;
          }
          else if (!Names.matches(stored, name))
          {
            continue;
          }
        }
        var row:Object = monsterRow(mon);
        monsters.push(row);
        if (firstHere && row.cell === firstHere && row.available
            && row.monMapId > 0 && row.monMapId == int(row.monMapId))
        {
          break;
        }
      }

      return monsters;
    }

    [BridgeExport]
    public static function getAvailableMonstersHere(first:Object = null):*
    {
      var game:Object = Main.Game;
      var monsters:Array = [];
      if (!Player.hasAvatar() || !game.world.monsters)
      {
        return monsters;
      }

      var cell:String = String(game.world.strFrame || "");
      var lowerCell:String = cell.toLowerCase();
      for each (var mon:Object in game.world.monsters)
      {
        var leaf:Object = mon ? mon.dataLeaf : null;
        if (!leaf || !mon.objData || !mon.pMC || !(leaf.intState > 0)
            || (leaf.strFrame !== cell && String(leaf.strFrame || "").toLowerCase() != lowerCell))
        {
          continue;
        }

        var id:Number = Number(leaf.MonMapID);
        if (first != null)
        {
          if (!(id > 0) || id != int(id))
          {
            continue;
          }
          if (id === first || first === "*")
          {
            return id;
          }
          if (first is Number)
          {
            continue;
          }
          var name:* = mon.objData.strMonName;
          if (!Names.NON_ASCII.test(name))
          {
            if (Names.matches(name, String(first)))
            {
              return id;
            }
            continue;
          }
          // Rust compares Unicode names. Keep this row and all later candidates in order.
          first = null;
        }
        monsters.push({monMapId: id, name: String(mon.objData.strMonName || "")});
      }

      return monsters;
    }

    [BridgeExport]
    public static function requestMonsterDrops(monsterMapId:Number):Boolean
    {
      var game:Object = Main.Game;
      if (!game || !game.world || isNaN(monsterMapId) || monsterMapId <= 0)
      {
        return false;
      }

      for each (var mon:Object in game.world.getMonstersByCell(game.world.strFrame))
      {
        if (mon && mon.dataLeaf && Number(mon.dataLeaf.MonMapID) == monsterMapId)
        {
          game.sfc.sendXtMessage("zm", "getMonsterDrops", [monsterMapId], "str", game.world.curRoom);
          return true;
        }
      }

      return false;
    }

    private static function getMonsterByName(name:String):Object
    {
      if (!name)
      {
        return null;
      }

      name = name.replace(/^\s+|\s+$/g, "").toLowerCase();
      if (name == "")
      {
        return null;
      }

      var game:Object = Main.Game;
      for each (var mon:Object in game.world.getMonstersByCell(game.world.strFrame))
      {
        if (mon.pMC)
        {
          var rawName:* = mon.objData && mon.objData.strMonName ? mon.objData.strMonName : mon.pMC.pname.ti.text;
          var monsterName:String = String(rawName).replace(/^\s+|\s+$/g, "").toLowerCase();
          if ((monsterName == name || name == "*") && mon.dataLeaf.intState > 0)
          {
            return mon;
          }
        }
      }

      return null;
    }


    private static function getMonsterByMonsterMapId(monsterMapId:Number):Object
    {
      if (isNaN(monsterMapId) || monsterMapId <= 0)
      {
        return null;
      }

      var game:Object = Main.Game;
      for each (var mon:Object in game.world.getMonstersByCell(game.world.strFrame))
      {
        if (mon.pMC)
        {
          if (mon != null && mon.dataLeaf != null && mon.dataLeaf.MonMapID == monsterMapId)
          {
            return mon;
          }
        }
      }

      return null;
    }


    [BridgeExport]
    public static function getMonster(selector:Object):Object
    {
      if (!selector)
      {
        return null;
      }

      if ("name" in selector)
      {
        return getMonsterByName(getStringSelector(selector, "name"));
      }

      if ("monsterMapId" in selector)
      {
        return getMonsterByMonsterMapId(getNumberSelector(selector, "monsterMapId"));
      }

      return null;
    }


    [BridgeExport]
    public static function getCells():Array
    {
      var game:Object = Main.Game;
      var cells:Array = [];
      for each (var cell:Object in game.world.map.currentScene.labels)
      {
        cells.push(cell.name);
      }
      return cells;
    }


    [BridgeExport]
    public static function getCellPads():Array
    {
      var game:Object = Main.Game;
      var cellPads:Array = new Array();
      var cellPadsCnt:int = game.world.map.numChildren;
      for (var i:int = 0; i < cellPadsCnt; ++i)
      {
        var child:DisplayObject = game.world.map.getChildAt(i);
        if (padNames.test(child.name))
        {
          cellPads.push(child.name);
        }
      }

      return cellPads;
    }

    [BridgeExport]
    public static function reload():void
    {
      var game:Object = Main.Game;
      game.world.reloadCurrentMap();
    }

    [BridgeExport]
    public static function getPendingMapLoad():String
    {
      if (!Auth.isLoggedIn())
      {
        return null;
      }

      var world:Object = Main.Game.world;
      if (!world || !world.strMapFileName || !world.ldr_map || world.mapEntered)
      {
        return null;
      }

      // AQW clears mapLoadInProgress on failure and before the last monsters load.
      var text:String = Main.getConnMcText();
      if (text.indexOf("Loading Map") != 0 && text.indexOf("Map File: ") != 0)
      {
        return null;
      }

      return world.ldr_map.name;
    }

    [BridgeExport]
    public static function retryMapLoad(loaderName:String):void
    {
      if (loaderName && loaderName == getPendingMapLoad())
      {
        reload();
        // AQW reuses the mounted dialog. Give the retry a fresh auto-relogin timeout.
        Main.getInstance().emitConnectionDialog(true);
      }
    }


    [BridgeExport]
    public static function loadSwf(swf:String):void
    {
      var game:Object = Main.Game;
      game.world.loadMap(swf);
    }


    [BridgeExport]
    public static function getMapItem(itemId:int):void
    {
      if (!itemId)
      {
        return;
      }

      var game:Object = Main.Game;
      game.world.getMapItem(itemId);
    }


    [BridgeExport]
    public static function setSpawnPoint(cell:String = null, pad:String = null):void
    {
      var game:Object = Main.Game;
      if (!cell)
      {
        cell = game.world.strFrame;
      }

      if (!pad)
      {
        pad = game.world.strPad;
      }

      game.world.setSpawnPoint(cell, pad);
    }
  }
}
