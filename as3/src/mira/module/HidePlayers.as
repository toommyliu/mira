package mira.module {
	public class HidePlayers extends FrameEffect {
		public static const instance:HidePlayers = new HidePlayers();

		override protected function onToggle(game:*):void {
			if (running || !enabled) {
				reconcilePlayers(game);
			}
		}

		override protected function onFrame(game:*):void {
			reconcilePlayers(game);
		}

		private function reconcilePlayers(game:*):void {
			var world:* = game.world;
			if (!world) {
				return;
			}

			// The game's Hide Players option can change while Mira is hiding everyone.
			var data:Object = enabled ? null : game.litePreference.data;
			var visible:Boolean = !enabled && !data.bHidePlayers;
			var options:Object = data && data.bHidePlayers ? data.dOptions : null;
			for each (var player:* in world.avatars) {
				reconcilePlayer(player, visible, options);
			}
		}

		private function reconcilePlayer(player:*, visible:Boolean, options:Object):void {
			if (!player || player.isMyAvatar || !player.pMC) {
				return;
			}

			setVisible(player.pMC.mcChar, visible);
			setVisible(player.pMC.pname, visible || (options && options.showNames));
			setVisible(player.pMC.shadow, visible || (options && options.showShadows));
			setVisible(player.petMC, !enabled && player.pMC.visible);
			setVisible(player.pMC.cShadow, visible);
			setAlpha(player.pMC.shadow, enabled ? 0 : 1);
		}

		private function setVisible(target:*, visible:Boolean):void {
			if (target && target.visible != visible) {
				target.visible = visible;
			}
		}

		private function setAlpha(target:*, alpha:Number):void {
			if (target && target.alpha != alpha) {
				target.alpha = alpha;
			}
		}
	}
}
