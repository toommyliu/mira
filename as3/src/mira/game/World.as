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
    public static function getLocation():Object
    {
      var at:Object = location();
      if (at && at.map != null)
      {
        var data:Object = Main.Game.world.myAvatar.objData;
        if (data)
        {
          at.strUsername = data.strUsername;
          at.guild = data.guild ? {Name: data.guild.Name} : null;
          at.intLevel = data.intLevel;
          at.strClassName = data.strClassName;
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

    /** Reports whether AQW has finished initializing the requested cell. */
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
      var _loc_2:* = undefined;
      var _loc_3:* = undefined;
      var _loc_4:* = undefined;
      var _loc_5:* = undefined;
      _loc_2 = game.world.lock[gameAction];
      _loc_3 = new Date();
      _loc_4 = _loc_3.getTime();
      _loc_5 = _loc_4 - _loc_2.ts;
      return _loc_5 < _loc_2.cd ? false : true;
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
    [BridgeTsReturnType("number[]")]
    public static function getAvailableMonsterMapIds():Array
    {
      var game:Object = Main.Game;
      var ids:Array = [];

      for each (var mon:Object in game.world.getMonstersByCell(game.world.strFrame))
      {
        if (!mon || !mon.dataLeaf)
        {
          continue;
        }

        var monsterMapId:Number = Number(mon.dataLeaf.MonMapID);
        if (!isNaN(monsterMapId) && isMonsterAvailable(monsterMapId))
        {
          ids.push(monsterMapId);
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
        state: leaf.intState == null ? null : Number(leaf.intState),
        available: Boolean(mon.pMC) && leaf.intState > 0,
        aggressive: data.bRed == 1,
        auras: Auras.rows(leaf)
      };
    }

    [BridgeExport]
    public static function getMonsters(cell:String = null):Array
    {
      var game:Object = Main.Game;
      var monsters:Array = [];
      var wanted:String = cell == null ? null : cell.toLowerCase();
      if (!game || !game.world || !game.world.monsters)
      {
        return monsters;
      }

      for each (var mon:Object in game.world.monsters)
      {
        if (!mon || !mon.objData || !mon.dataLeaf
            || (wanted != null && String(mon.dataLeaf.strFrame || "").toLowerCase() != wanted))
        {
          continue;
        }

        monsters.push(monsterRow(mon));
      }

      return monsters;
    }

    private static var nonAscii:RegExp = /[^\x00-\x7f]/;
    private static var trimName:RegExp = /^[\x09-\x0d ]+|[\x09-\x0d ]+$/g;

    [BridgeExport]
    public static function findMonsters(cell:String = null, id:Number = 0, name:String = null, first:Boolean = false, index:int = -1):Array
    {
      var world:Object = Main.Game ? Main.Game.world : null;
      if (!world || !world.monsters)
      {
        return [];
      }

      var rows:Array = [];
      var wanted:String = cell == null ? null : cell.toLowerCase();
      var mon:Object;
      if (index >= 0 && name == null && index < world.monsters.length
          && world.monmap && world.monmap.length == world.monsters.length
          && world.monmap[index] && Number(world.monmap[index].MonMapID) == id)
      {
        mon = world.monsters[index];
        if (mon && mon.objData && mon.dataLeaf && Number(mon.dataLeaf.MonMapID) == id
            && (wanted == null || String(mon.dataLeaf.strFrame || "").toLowerCase() == wanted))
        {
          return [monsterRow(mon)];
        }
      }

      var here:String = String(world.strFrame || "");
      if (first && nonAscii.test(here))
      {
        first = false;
      }
      here = here.toLowerCase();
      var elsewhere:Object;
      for each (mon in world.monsters)
      {
        if (!mon || !mon.objData || !mon.dataLeaf)
        {
          continue;
        }
        var slot:Number = Number(mon.dataLeaf.MonMapID);
        if (!(slot > 0) || !isFinite(slot) || (name == null && slot != id))
        {
          continue;
        }
        var frame:String = String(mon.dataLeaf.strFrame || "");
        if (wanted != null && frame.toLowerCase() != wanted)
        {
          continue;
        }
        if (name != null && name != "*")
        {
          var actual:String = String(mon.objData.strMonName || "");
          // Rust handles Unicode casing. Include every possible match in map order.
          if (nonAscii.test(actual))
          {
            if (first)
            {
              return findMonsters(cell, id, name, false);
            }
          }
          else if (actual.replace(trimName, "").toLowerCase() != name)
          {
            continue;
          }
        }
        if (!first)
        {
          rows.push(monsterRow(mon));
        }
        else if (!nonAscii.test(frame) && frame.toLowerCase() == here)
        {
          return [monsterRow(mon)];
        }
        else if (!elsewhere)
        {
          elsewhere = mon;
        }
      }
      if (elsewhere)
      {
        rows.push(monsterRow(elsewhere));
      }
      return rows;
    }

    [BridgeExport]
    public static function getAvailableMonstersHere():Array
    {
      var game:Object = Main.Game;
      var monsters:Array = [];
      if (!game || !game.world || !game.world.monsters)
      {
        return monsters;
      }

      var cell:String = String(game.world.strFrame || "").toLowerCase();
      for each (var mon:Object in game.world.monsters)
      {
        if (!mon || !mon.objData || !mon.dataLeaf || !mon.pMC || !(mon.dataLeaf.intState > 0)
            || String(mon.dataLeaf.strFrame || "").toLowerCase() != cell)
        {
          continue;
        }

        monsters.push({
          monMapId: Number(mon.dataLeaf.MonMapID),
          name: String(mon.objData.strMonName || "")
        });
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
          var monsterName:String = mon.pMC.pname.ti.text.replace(/^\s+|\s+$/g, "").toLowerCase();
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


    [BridgeTsParamType("selector: FlashTypes.MonsterSelector")]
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
