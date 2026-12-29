package mira.game {
  import flash.events.MouseEvent;
  import mira.Main;

  [BridgeNamespace("skua")]
  public class Skua {
    [BridgeExport]
    public static function isLoggedIn():String {
      return String(Auth.isLoggedIn());
    }

    [BridgeExport]
    public static function mapLoaded():Boolean {
      var game:Object = Main.Game;
      return (!game.world || game.world.mapLoadInProgress !== true) && Main.isNull("mcConnDetail.stage");
    }

    [BridgeExport]
    public static function mapTitle():String {
      return mapLoaded() ? Main.resolvePath(Main.Game, ["ui", "mcInterface", "areaList", "title", "t1", "text"], true) as String : null;
    }

    private static function quests(completed:Boolean):String {
      var rows:Array = [];
      var world:Object = Main.Game.world;
      for each (var quest:Object in world ? world.questTree : null) {
        if (quest && (completed ? quest.status === "c" : quest.status != null)) {
          rows.push(quest);
        }
      }
      return JSON.stringify(rows);
    }

    [BridgeExport]
    public static function activeQuests():String {
      return quests(false);
    }

    [BridgeExport]
    public static function completedQuests():String {
      return quests(true);
    }

    [BridgeExport]
    public static function isKicked():String {
      var login:Object = Main.Game.mcLogin;
      return String(login != null && login.warning.visible);
    }

    [BridgeExport]
    public static function walkTo(xPos:int, yPos:int, walkSpeed:int):void {
      Player.walk(xPos, yPos, walkSpeed == 8 ? Main.Game.world.WALKSPEED : walkSpeed);
    }

    [BridgeExport]
    public static function untargetSelf():void {
      var world:Object = Main.Game.world;
      if (world.myAvatar.target === world.myAvatar) {
        world.cancelTarget();
      }
    }

    [BridgeExport]
    public static function attackPlayer(name:String):String {
      var world:Object = Main.Game.world;
      var avatar:Object = world.getAvatarByUserName(name);
      if (!avatar || !avatar.pMC) {
        return "false";
      }
      world.setTarget(avatar);
      world.approachTarget();
      return "true";
    }

    [BridgeExport]
    public static function rejectExcept(whitelist:String):String {
      var keep:Array = whitelist.split(",");
      if (Main.Game.litePreference.data.bCustomDrops) {
        var drops:Object = Main.Game.cDropsUI;
        if (!drops || !(drops.invTree is Array)) {
          return "false";
        }
        // onBtNo reads every ItemID and splices invTree synchronously.
        var items:Array = drops.invTree;
        var reject:Array = [];
        for (var index:int = 0; index < items.length; ++index) {
          var item:Object = items[index];
          if (!item || item.ItemID == null || !(item.sName is String)) {
            return "false";
          }
          if (keep.indexOf(item.sName.toLowerCase()) < 0) {
            reject.push(item);
          }
        }
        for each (var drop:Object in reject) {
          drops.onBtNo(drop);
        }
      } else {
        var stack:Object = Main.Game.ui.dropStack;
        // Clicking No can remove the frame immediately.
        for (var i:int = stack.numChildren - 1; i >= 0; --i) {
          var frame:Object = stack.getChildAt(i);
          if (!DropList.isDropFrame(frame)) {
            continue;
          }
          var shown:Array = DropList.nameAndCount(frame.cnt.strName.text.toLowerCase());
          if (shown && keep.indexOf(shown[1]) < 0) {
            frame.cnt.nbtn.dispatchEvent(new MouseEvent(MouseEvent.CLICK));
          }
        }
      }
      return "true";
    }

    [BridgeExport]
    public static function sendClientPacket(packet:String, type:String):void {
      Main.sendClientPacket(packet, type);
    }

    [BridgeExport]
    public static function jumpCorrectRoom(cell:String, pad:String, autoCorrect:Boolean = true, clientOnly:Boolean = false):void {
      Main.Game.world.moveToCell(cell, pad, clientOnly);
    }

    [BridgeExport]
    public static function disableDeathAd(enable:Boolean):void {
      Main.Game.userPreference.data.bDeathAd = !enable;
    }

    [BridgeExport]
    public static function cellPlayers():String {
      var world:Object = Main.Game.world;
      var tree:Object = world ? world.uoTree : null;
      if (!tree || tree is Array || typeof tree != "object") {
        return "null";
      }
      var cell:String = world.strFrame || "";
      var rows:Array = [];
      for each (var leaf:Object in tree) {
        if (leaf == null) {
          rows.push(null);
        } else if (leaf is Array || typeof leaf != "object") {
          return "null";
        } else if (leaf.strFrame === cell) {
          // Auras can point back to the leaf, so serialize only PlayerInfo fields.
          rows.push({
            uoName: leaf.uoName,
            intHP: leaf.intHP,
            intHPMax: leaf.intHPMax,
            intMP: leaf.intMP,
            sta: leaf.sta,
            afk: leaf.afk,
            entID: leaf.entID,
            intLevel: leaf.intLevel,
            strFrame: leaf.strFrame,
            strPad: leaf.strPad,
            tx: leaf.tx,
            ty: leaf.ty,
            intState: leaf.intState
          });
        }
      }
      return JSON.stringify(rows);
    }

    private static function monsterData(avatar:Object):Object {
      var data:Object = {};
      for (var field:String in avatar.objData) {
        data[field] = avatar.objData[field];
      }
      var leaf:Object = avatar.dataLeaf;
      if (leaf) {
        data.intHP = leaf.intHP;
        data.intHPMax = leaf.intHPMax;
        data.intState = leaf.intState;
      }
      return data;
    }

    internal static function hasMonsterData(monster:Object, cell:* = undefined):Boolean {
      return monster && monster.objData && monster.objData.strMonName is String &&
        (cell === undefined || monster.pMC && monster.dataLeaf && monster.dataLeaf.strFrame == cell);
    }

    [BridgeExport]
    public static function availableMonsters():String {
      var world:Object = Main.Game.world;
      var cell:String = world.strFrame;
      var rows:Array = [];
      for each (var monster:Object in world.monsters) {
        if (hasMonsterData(monster, cell)) {
          rows.push(monsterData(monster));
        }
      }
      return JSON.stringify(rows);
    }

    [BridgeExport]
    public static function getMonsters():String {
      var rows:Array = [];
      for each (var monster:Object in Main.Game.world.monsters) {
        if (hasMonsterData(monster)) {
          rows.push(monsterData(monster));
        }
      }
      return JSON.stringify(rows);
    }

    [BridgeExport]
    public static function currentMonsters():String {
      var world:Object = Main.Game.world;
      var cell:String = (Player.getCell() || "").toLowerCase();
      var rows:Array = [];
      for each (var monster:Object in world ? world.monsters : null) {
        if (hasMonsterData(monster) && monster.objData.strFrame != null && String(monster.objData.strFrame).toLowerCase() == cell) {
          rows.push(monsterData(monster));
        }
      }
      return JSON.stringify(rows);
    }

    internal static function currentTarget(cancelInvalid:Boolean = true):Object {
      var world:Object = Main.Game.world;
      if (!world || !world.myAvatar) {
        return null;
      }
      var target:Object = world.myAvatar.target;
      if (!target || (target.dataLeaf && target.dataLeaf.intHP <= 0)) {
        if (cancelInvalid) {
          world.cancelTarget();
        }
        return null;
      }
      return target;
    }

    [BridgeExport]
    public static function getTargetMonster():String {
      var target:Object = currentTarget();
      return target ? JSON.stringify(monsterData(target)) : "{}";
    }

    [BridgeExport]
    public static function hasTarget():Boolean {
      var target:Object = currentTarget();
      return target && target.dataLeaf && target.dataLeaf.intHP > 0 && target.dataLeaf.intState > 0;
    }

    private static function playing():Boolean {
      var state:* = Player.getAvatarState();
      return state == 1 || state == 2;
    }

    private static function canonicalInt(value:*):Boolean {
      var id:int = int(value);
      return value === id || value === String(id);
    }

    [BridgeExport]
    public static function restReady():* {
      if (!playing()) {
        return true;
      }
      var me:Object = Main.Game.world.myAvatar;
      var leaf:Object = me.dataLeaf;
      if (int(leaf.intHP) < int(leaf.intHPMax)) {
        return false;
      }
      // Skua reads current MP from objData. Player.isFullyRested uses dataLeaf.
      var mana:* = "intMP" in me.objData ? me.objData.intMP : 0;
      return canonicalInt(mana) ? int(mana) >= int(leaf.intMPMax) : null;
    }

    [BridgeExport]
    public static function monsterSpawnReady(query:Object):* {
      if (!playing()) {
        return true;
      }
      var world:Object = Main.Game.world;
      var cell:String = world.strFrame;
      var matched:Boolean = false;
      for each (var monster:Object in world.monsters) {
        if (!hasMonsterData(monster, cell)) {
          continue;
        }
        var data:Object = monster.objData;
        // Rust decodes the whole list before matching and folds Unicode names.
        if (!canonicalInt(data.MonID) || !canonicalInt(data.MonMapID) ||
            (query is String && Names.NON_ASCII.test(data.strMonName))) {
          return null;
        }
        matched ||= query is String
          ? Names.matches(data.strMonName, String(query))
          : query == null || data.MonID == query || data.MonMapID == query;
      }
      return matched;
    }

    [BridgeExport]
    public static function questRangeReady(startId:int, endId:int, initial:Number):* {
      if (!playing()) {
        return true;
      }

      var tree:Object = Main.Game.world.questTree;
      var count:int = 0;
      var matched:Boolean = false;
      for (var key:String in tree) {
        var quest:Object = tree[key];
        var value:* = quest && "QuestID" in quest ? quest.QuestID : null;
        var id:int = int(value);
        // Leave noncanonical keys and IDs to the wire decoder.
        if (String(int(key)) != key || (value !== id && value !== String(id))) {
          return null;
        }
        count++;
        if (id >= startId && id <= endId) {
          matched = true;
        }
      }
      return !(tree is Array) && (matched || count > initial);
    }

    [BridgeExport]
    public static function questReady(questId:int, inProgress:Boolean):Boolean {
      return !playing() || Quests.isInProgress(questId) == inProgress;
    }

    [BridgeExport]
    public static function dropReady(query:Object, present:Boolean):Boolean {
      if (!playing()) {
        return true;
      }
      if (query == null) {
        return !present;
      }
      var selector:Object = query === "*" ? null : (query is String ? {name: query} : {itemId: query});
      return DropList.contains(selector, 1) == present;
    }

    [BridgeExport]
    public static function monsterDeath():Boolean {
      if (!playing() || !hasTarget()) {
        return true;
      }
      var me:Object = Main.Game.world.myAvatar;
      if (me.target === me) {
        Combat.cancelTarget();
        return !me.target;
      }
      return false;
    }

    [BridgeExport]
    public static function isPlayerLoaded():Boolean {
      try {
        var world:Object = Main.Game.world;
        return world.myAvatar.items.length > 0 && !world.mapLoadInProgress && Boolean(world.myAvatar.pMC.artLoaded());
      } catch (e:Error) {
        return false;
      }
      return false;
    }

    [BridgeExport]
    public static function skillTurn(ignoreTarget:Boolean):Object {
      var alive:Boolean = playing();
      if (!alive || (!ignoreTarget && !hasTarget()) || !isPlayerLoaded()) {
        return {alive: alive, ready: false};
      }
      var world:Object = Main.Game.world;
      var data:Object = world.myAvatar.objData;
      return {
        alive: true, ready: true,
        cooldown: int(Combat.globalCooldown(world, new Date().time)),
        rank: data ? int(data.iRank) : 0
      };
    }

    [BridgeExport]
    public static function canUseSkill(index:int, ignoreTarget:Boolean = false):String {
      return String(Combat.skillReady(index, ignoreTarget));
    }

    [BridgeExport]
    public static function globalCooldownRemaining():String {
      return String(Combat.globalCooldown(Main.Game.world, new Date().time));
    }
  }
}
