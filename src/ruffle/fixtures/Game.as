package {
  import flash.display.MovieClip;
  import flash.events.Event;
  import flash.events.EventDispatcher;
  import flash.external.ExternalInterface;

  public dynamic class Game extends MovieClip {
    public var params:Object = {};
    public var sfc:EventDispatcher = new Client();
    public var ui:Object = {mcPortrait: {strName: {text: ""}}, mcPortraitTarget: {strName: {text: ""}}};
    public var world:Object;
    private var renders:int = 0;

    public function Game() {
      var game:Game = this;
      world = {
        updatePortrait: function(avatar:Object):void {
          game.ui.mcPortrait.strName.text = avatar.objData.strUsername.toUpperCase();
        }
      };
      world.myAvatar = {objData: {strUsername: "Player", guild: {Name: "Order"}}};
      world.myAvatar.target = world.myAvatar;
      joinMap();
      addEventListener(Event.ADDED_TO_STAGE, function(event:Event):void {
        stage.addEventListener(Event.RENDER, function(event:Event):void {
          renders++;
        });
      });
      ExternalInterface.addCallback("fixture.state", state);
      ExternalInterface.addCallback("fixture.joinMap", joinMap);
      ExternalInterface.addCallback("fixture.packet", packet);
    }

    private function state():Array {
      var name:Object = world.myAvatar.pMC.pname;
      return [renders, name.ti.text, name.tg.text, ui.mcPortrait.strName.text, ui.mcPortraitTarget.strName.text];
    }

    private function joinMap():void {
      var avatar:Object = world.myAvatar;
      var name:Object = {ti: {text: ""}, tg: {text: ""}};
      avatar.pMC = {
        pname: name,
        updateName: function():void {
          name.ti.text = avatar.objData.strUsername;
          name.tg.text = "< " + avatar.objData.guild.Name + " >";
        }
      };
      avatar.pMC.updateName();
      world.updatePortrait(avatar);
      ui.mcPortraitTarget.strName.text = ui.mcPortrait.strName.text;
    }

    private function packet():void {
      sfc.dispatchEvent(new Packet());
    }
  }
}

import flash.events.Event;
import flash.events.EventDispatcher;

dynamic class Client extends EventDispatcher {}

class Packet extends Event {
  public var params:Object = {type: "json", dataObj: {cmd: "moveToArea"}};

  public function Packet() {
    super("onExtensionResponse");
  }
}
