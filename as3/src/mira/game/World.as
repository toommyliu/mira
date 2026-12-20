package mira.game
{
import mira.Main;
import flash.display.DisplayObject;

[BridgeNamespace("world")]
public class World
  {
    private static const SPACE:String = "[\\x09-\\x0d\\x20\\u0085\\u00A0\\u1680\\u2000-\\u200A\\u2028\\u2029\\u202F\\u205F\\u3000]";
    private static const monsterPadding:RegExp = new RegExp("^" + SPACE + "+|" + SPACE + "+$", "g");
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
        state: int(leaf.intState),
        available: Boolean(mon.pMC) && leaf.intState > 0,
        aggressive: data.bRed == 1,
        auras: Auras.rows(leaf)
      };
    }

    // Ruffle replaces unpaired UTF-16 surrogates when strings cross the bridge.
    private static function bridgeText(text:String):String
    {
      for (var i:int = 0; i < text.length; ++i)
      {
        var code:int = text.charCodeAt(i);
        if (code >= 0xD800 && code <= 0xDFFF)
        {
          var next:int = text.charCodeAt(i + 1);
          if (code <= 0xDBFF && next >= 0xDC00 && next <= 0xDFFF)
          {
            ++i;
          }
          else
          {
            text = text.slice(0, i) + "\uFFFD" + text.slice(i + 1);
          }
        }
      }
      return text;
    }

    private static function cellKey(cell:String):String
    {
      if (!/[^\x00-\x7f]/.test(cell))
      {
        return cell.toLowerCase();
      }
      return bridgeText(cell).replace(/[A-Z]/g,
        function(letter:String, ...rest):String { return letter.toLowerCase(); });
    }

    [BridgeExport]
    public static function findMonster(selector:Object, here:Boolean):Object
    {
      if (!Player.hasAvatar() || !Main.Game.world.monsters || !selector)
      {
        return null;
      }
      var world:Object = Main.Game.world;
      var cell:String = cellKey(world.strFrame || "");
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
        var local:Boolean = cellKey(mon.dataLeaf.strFrame || "") == cell;
        if (!local && (here || first))
        {
          continue;
        }
        if (name != null && name != "*")
        {
          var actual:String = String(mon.objData.strMonName || "");
          if (name.indexOf("\uFFFD") >= 0)
          {
            actual = bridgeText(actual);
          }
          if (actual.replace(monsterPadding, "").toLowerCase() != name)
          {
            continue;
          }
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
    public static function getMonsters(cell:String = null):Array
    {
      var game:Object = Main.Game;
      var monsters:Array = [];
      var wanted:String = cell == null ? null : cell.toLowerCase();
      if (!Player.hasAvatar() || !game.world.monsters)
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

    [BridgeExport]
    public static function getAvailableMonstersHere():Array
    {
      var game:Object = Main.Game;
      var monsters:Array = [];
      if (!Player.hasAvatar() || !game.world.monsters)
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
